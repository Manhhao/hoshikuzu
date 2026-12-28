use std::rc::Rc;
use std::sync::Arc;

use rustc_hash::FxHashMap;
use taffy::{
    AvailableSpace, CoreStyle, Layout, LayoutInput, LayoutOutput, LayoutPartialTree, MaybeResolve,
    NodeId, OofCandidates, OofPositioningArea, Point, ResolveOrZero, RunMode, Size, SizingMode,
};

use crate::css::properties::ComputedStyle;
use crate::css::types::{
    BorderCollapse, BorderStyle, Display, DisplayInside, DisplayOutside, Image, Size as CssSize,
    TableLayout, VerticalAlign,
};
use crate::css::values::{LengthPercentage, Rgba};
use crate::layout::snap;
use crate::popup::taffy_style::{TaffyStyle, resolve_calc_value};

use super::{BoxTree, ItemContent, display_inside, display_outside, layout_input};

pub(super) struct TableMetrics {
    rows: Vec<TableRow>,
    columns: usize,
    table_columns: TableColumns,
}

type TableRow = (
    Option<usize>,
    Option<usize>,
    Vec<(usize, usize, usize, usize)>,
);

#[derive(Clone, Copy, PartialEq)]
enum ColumnWidth {
    Auto,
    Length(f32),
    Percentage(f32, f32),
}

impl ColumnWidth {
    fn used(&self) -> f32 {
        match *self {
            ColumnWidth::Auto => 0.0,
            ColumnWidth::Length(length) => length,
            ColumnWidth::Percentage(_, border_padding) => border_padding,
        }
    }
}

fn fixed_column_sizes(specified: &[ColumnWidth], room: f32) -> Vec<f32> {
    let mut widths: Vec<f32> = specified
        .iter()
        .map(|width| match *width {
            ColumnWidth::Auto => 0.0,
            ColumnWidth::Length(length) => length,
            ColumnWidth::Percentage(percentage, border_padding) => {
                room * percentage / 100.0 + border_padding
            }
        })
        .collect();
    let sum_of = |widths: &[f32], kind: fn(&ColumnWidth) -> bool| -> f32 {
        widths
            .iter()
            .zip(specified)
            .filter(|(_, width)| kind(width))
            .map(|(width, _)| width)
            .sum()
    };
    let is_length = |width: &ColumnWidth| matches!(width, ColumnWidth::Length(_));
    let is_percentage = |width: &ColumnWidth| matches!(width, ColumnWidth::Percentage(..));
    let mut total_length = sum_of(&widths, is_length);
    let mut total_percentage = sum_of(&widths, is_percentage);
    let mut total = total_length + total_percentage;
    let auto_columns = specified
        .iter()
        .filter(|width| **width == ColumnWidth::Auto)
        .count();

    if auto_columns == 0 || total > room {
        if total != room {
            if total_length > 0.0 && total < room {
                for (width, kind) in widths.iter_mut().zip(specified) {
                    if is_length(kind) {
                        *width *= room / total;
                    }
                }
                total_length = sum_of(&widths, is_length);
            }

            if total_percentage > 0.0 {
                let remaining = room - total_length;
                for (width, kind) in widths.iter_mut().zip(specified) {
                    if is_percentage(kind) {
                        *width *= remaining / total_percentage;
                    }
                }
                total_percentage = sum_of(&widths, is_percentage);
            }
            total = total_length + total_percentage;
        }
    } else {
        let mut remaining = room - total;
        let mut left = auto_columns;
        let mut last = 0;
        for (c, kind) in specified.iter().enumerate() {
            if *kind != ColumnWidth::Auto {
                continue;
            }

            let width = remaining / left as f32;
            widths[c] = width;
            remaining -= width;
            if remaining == 0.0 {
                break;
            }
            last = c;
            left -= 1;
        }
        widths[last] += remaining;
        total = room;
    }

    if total < room && !widths.is_empty() {
        let mut remaining = room - total;
        for c in (0..widths.len()).rev() {
            let width = remaining / (c + 1) as f32;
            remaining -= width;
            widths[c] += width;
        }
        *widths.last_mut().unwrap() += remaining;
    }

    widths
}

enum TableColumns {
    Fixed(Vec<ColumnWidth>),
    Auto(Vec<AutoColumn>, f32),
}

impl TableColumns {
    fn intrinsic_widths(&self) -> (f32, f32) {
        match self {
            TableColumns::Fixed(specified) => {
                let used = specified.iter().map(ColumnWidth::used).sum();
                (used, used)
            }
            TableColumns::Auto(columns, span_max) => (
                columns.iter().map(|column| column.effective_min).sum(),
                columns
                    .iter()
                    .map(|column| column.effective_max)
                    .sum::<f32>()
                    .max(*span_max),
            ),
        }
    }
}

#[derive(Clone)]
struct AutoColumn {
    min: f32,
    max: f32,
    width: ColumnWidth,
    effective_min: f32,
    effective_max: f32,
    effective_width: ColumnWidth,
    is_empty: bool,
}

impl Default for AutoColumn {
    fn default() -> AutoColumn {
        AutoColumn {
            min: 0.0,
            max: 0.0,
            width: ColumnWidth::Auto,
            effective_min: 0.0,
            effective_max: 0.0,
            effective_width: ColumnWidth::Auto,
            is_empty: true,
        }
    }
}

fn percentage_of(width: ColumnWidth) -> Option<f32> {
    match width {
        ColumnWidth::Percentage(percentage, _) => Some(percentage),
        _ => None,
    }
}

fn spread_spanning_cell(
    columns: &mut [AutoColumn],
    width: Option<ColumnWidth>,
    min: f32,
    max: f32,
    column_spacing: f32,
) -> f32 {
    let mut cell_width = width.unwrap_or(ColumnWidth::Auto);
    let (mut cell_min, mut cell_max) = (min + column_spacing, max + column_spacing);
    let (mut total_percent, mut span_min, mut span_max, mut fixed_width) = (0.0, 0.0, 0.0, 0.0);
    let (mut all_percent, mut all_fixed, mut have_auto, mut span_is_empty) =
        (true, true, false, true);

    for column in columns.iter_mut() {
        match column.width {
            ColumnWidth::Percentage(percentage, _) => {
                total_percent += percentage;
                all_fixed = false;
            }
            ColumnWidth::Length(length) if length > 0.0 => {
                fixed_width += length;
                all_percent = false;
            }
            _ => {
                have_auto = true;
                match percentage_of(column.effective_width) {
                    Some(percentage) => total_percent += percentage,
                    None => {
                        column.effective_width = ColumnWidth::Auto;
                        all_percent = false;
                    }
                }
                all_fixed = false;
            }
        }
        if !column.is_empty {
            span_is_empty = false;
        }
        span_min += column.effective_min;
        span_max += column.effective_max;
        cell_min -= column_spacing;
        cell_max -= column_spacing;
    }

    let mut max_width = 0.0f32;
    if let Some(percentage) = percentage_of(cell_width) {
        if total_percent > percentage || all_percent {
            cell_width = ColumnWidth::Auto;
        } else {
            max_width = span_max.max(cell_max) * 100.0 / percentage;
            let mut missing = percentage - total_percent;
            let mut total_width: f32 = columns
                .iter()
                .filter(|column| percentage_of(column.effective_width).is_none())
                .map(|column| column.effective_max)
                .sum();
            for column in columns.iter_mut() {
                if percentage_of(column.effective_width).is_none() {
                    let share = if total_width != 0.0 {
                        column.effective_max / total_width
                    } else {
                        1.0
                    };
                    let percent = missing * share;
                    total_width -= column.effective_max;
                    missing -= percent;
                    column.effective_width = if percent > 0.0 {
                        ColumnWidth::Percentage(percent, 0.0)
                    } else {
                        ColumnWidth::Auto
                    };
                }
                if total_width <= 0.0 {
                    break;
                }
            }
        }
    }

    let distribute_by_percent = |columns: &mut [AutoColumn],
                                 total: f32,
                                 percent_of: &dyn Fn(&AutoColumn) -> Option<f32>,
                                 cell_max: &mut f32| {
        let mut allocated = 0.0;
        for column in columns.iter_mut() {
            let Some(percent) = percent_of(column) else {
                continue;
            };
            let column_max = percent * *cell_max / total;
            column.effective_min = column.effective_min.max(percent * cell_min / total);
            column.effective_max = column_max;
            allocated += column_max;
        }
        *cell_max -= allocated;
    };

    if cell_min > span_min {
        if all_fixed {
            for column in columns.iter_mut() {
                if fixed_width <= 0.0 {
                    break;
                }
                let ColumnWidth::Length(length) = column.width else {
                    continue;
                };
                let width = column.effective_min.max(cell_min * length / fixed_width);
                fixed_width -= length;
                cell_min -= width;
                column.effective_min = width;
            }
        } else if all_percent {
            distribute_by_percent(
                columns,
                total_percent,
                &|column| percentage_of(column.width).or(percentage_of(column.effective_width)),
                &mut cell_max,
            );
        } else if fixed_width <= 0.0 && total_percent > 0.0 && have_auto {
            let has_converted_auto = columns.iter().any(|column| {
                column.width == ColumnWidth::Auto && percentage_of(column.effective_width).is_some()
            });
            if has_converted_auto && percentage_of(cell_width).is_none() {
                let total_effective: f32 = columns
                    .iter()
                    .filter_map(|column| percentage_of(column.effective_width))
                    .sum();
                if total_effective > 0.0 {
                    distribute_by_percent(
                        columns,
                        total_effective,
                        &|column| percentage_of(column.effective_width),
                        &mut cell_max,
                    );
                }
            }
        } else {
            let (mut remaining_max, mut remaining_min) = (span_max, span_min);
            let is_kept_fixed = |column: &AutoColumn, fixed_width: f32, cell_min: f32| {
                matches!(column.width, ColumnWidth::Length(_))
                    && have_auto
                    && fixed_width <= cell_min
            };
            for column in columns.iter_mut() {
                if remaining_max < 0.0 {
                    break;
                }
                if let ColumnWidth::Length(length) = column.width
                    && is_kept_fixed(column, fixed_width, cell_min)
                {
                    let width = column.effective_min.max(length);
                    fixed_width -= length;
                    remaining_min -= column.effective_min;
                    remaining_max -= column.effective_max;
                    cell_min -= width;
                    column.effective_min = width;
                }
            }
            for column in columns.iter_mut() {
                if remaining_max < 0.0 || remaining_min >= cell_min {
                    break;
                }
                if is_kept_fixed(column, fixed_width, cell_min) {
                    continue;
                }
                let share = if remaining_max != 0.0 {
                    cell_min * column.effective_max / remaining_max
                } else {
                    cell_min
                };
                let width = column
                    .effective_min
                    .max(share)
                    .min(column.effective_min + (cell_min - remaining_min));
                remaining_max -= column.effective_max;
                remaining_min -= column.effective_min;
                cell_min -= width;
                column.effective_min = width;
            }
        }
    }

    if percentage_of(cell_width).is_none() {
        if cell_max > span_max {
            for column in columns.iter_mut() {
                if span_max < 0.0 {
                    break;
                }
                let share = if span_max != 0.0 {
                    cell_max * column.effective_max / span_max
                } else {
                    cell_max
                };
                let width = column.effective_max.max(share);
                span_max -= column.effective_max;
                cell_max -= width;
                column.effective_max = width;
            }
        }
    } else {
        for column in columns.iter_mut() {
            column.max = column.max.max(column.min);
        }
    }

    if span_is_empty {
        for column in columns.iter_mut() {
            column.is_empty = false;
        }
    }

    max_width
}

fn auto_column_sizes(columns: &[AutoColumn], room: f32) -> Vec<f32> {
    let mut widths: Vec<f32> = columns.iter().map(|column| column.effective_min).collect();
    let mut available = room - widths.iter().sum::<f32>();
    let (mut fixed_count, mut auto_count, mut empty_auto_count) = (0, 0, 0);
    let (mut total_fixed, mut total_percent, mut total_auto, mut auto_allocated) =
        (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for (column, width) in columns.iter().zip(&widths) {
        match column.effective_width {
            ColumnWidth::Length(_) => {
                fixed_count += 1;
                total_fixed += column.effective_max;
            }
            ColumnWidth::Percentage(percentage, _) => total_percent += percentage,
            ColumnWidth::Auto if column.is_empty => empty_auto_count += 1,
            ColumnWidth::Auto => {
                auto_count += 1;
                total_auto += column.effective_max;
                auto_allocated += width;
            }
        }
    }

    if available > 0.0 && total_percent > 0.0 {
        for (column, width) in columns.iter().zip(&mut widths) {
            if let Some(percentage) = percentage_of(column.effective_width) {
                let wanted = column.effective_min.max(room * percentage / 100.0);
                available += *width - wanted;
                *width = wanted;
            }
        }
        if total_percent > 100.0 {
            let mut excess = room * (total_percent - 100.0) / 100.0;
            for (column, width) in columns.iter().zip(&mut widths).rev() {
                if percentage_of(column.effective_width).is_some() {
                    let reduction = width.min(excess);
                    excess -= reduction;
                    let narrower = column.effective_min.max(*width - reduction);
                    available += *width - narrower;
                    *width = narrower;
                }
            }
        }
    }

    if available > 0.0 {
        for (column, width) in columns.iter().zip(&mut widths) {
            if let ColumnWidth::Length(length) = column.effective_width
                && length > *width
            {
                available += *width - length;
                *width = length;
            }
        }
    }

    if available > 0.0 && auto_count > 0 {
        available += auto_allocated;
        let equal = (total_auto == 0.0).then_some(available / auto_count as f32);
        for (column, width) in columns.iter().zip(&mut widths) {
            if column.effective_width != ColumnWidth::Auto || column.is_empty {
                continue;
            }
            let candidate = equal.unwrap_or(available * column.effective_max / total_auto);
            *width = width.max(candidate);
            available -= *width;
            if equal.is_none() {
                total_auto -= column.effective_max;
                if total_auto <= 0.0 {
                    break;
                }
            }
        }
    }

    if available > 0.0 && fixed_count > 0 {
        for (column, width) in columns.iter().zip(&mut widths) {
            if matches!(column.effective_width, ColumnWidth::Length(_)) {
                if total_fixed <= 0.0 {
                    break;
                }
                let share = available * column.effective_max / total_fixed;
                available -= share;
                total_fixed -= column.effective_max;
                *width += share;
            }
        }
    }

    if available > 0.0 && total_percent > 0.0 && total_percent < 100.0 {
        for (column, width) in columns.iter().zip(&mut widths) {
            if let Some(percentage) = percentage_of(column.effective_width) {
                let share = available * percentage / total_percent;
                available -= share;
                total_percent -= percentage;
                *width += share;
                if available == 0.0 || total_percent == 0.0 {
                    break;
                }
            }
        }
    }

    if available > 0.0 && columns.len() > empty_auto_count {
        let mut total = columns.len() - empty_auto_count;
        for (column, width) in columns.iter().zip(&mut widths).rev() {
            if total == 0 {
                break;
            }
            if column.effective_width == ColumnWidth::Auto && column.is_empty {
                continue;
            }
            let share = available / total as f32;
            available -= share;
            total -= 1;
            *width += share;
        }
    }

    if available > 0.0 && empty_auto_count > 0 && columns.len() == empty_auto_count {
        let equal = available / empty_auto_count as f32;
        widths.fill(equal);
    }

    for kind in [
        ColumnWidth::Auto,
        ColumnWidth::Length(0.0),
        ColumnWidth::Percentage(0.0, 0.0),
    ] {
        if available < 0.0 {
            available = shrink_columns(columns, &mut widths, available, kind);
        }
    }

    widths
        .iter()
        .map(|width| (width * 64.0).ceil() / 64.0)
        .collect()
}

fn shrink_columns(
    columns: &[AutoColumn],
    widths: &mut [f32],
    mut available: f32,
    kind: ColumnWidth,
) -> f32 {
    let is_kind = |column: &AutoColumn| {
        std::mem::discriminant(&column.effective_width) == std::mem::discriminant(&kind)
    };
    let mut beyond_min: f32 = columns
        .iter()
        .zip(widths.iter())
        .filter(|(column, _)| is_kind(column))
        .map(|(column, width)| width - column.effective_min)
        .sum();
    for (column, width) in columns.iter().zip(widths.iter_mut()).rev() {
        if beyond_min <= 0.0 {
            break;
        }
        if is_kind(column) {
            let over = *width - column.effective_min;
            let reduction = available * over / beyond_min;
            *width += reduction;
            available -= reduction;
            beyond_min -= over;
            if available >= 0.0 {
                break;
            }
        }
    }

    available
}

fn row_positions(
    rows: &[TableRow],
    sizes: &[Vec<(f32, f32)>],
    columns: usize,
    top: f32,
    row_spacing: f32,
) -> Vec<f32> {
    let covers = |k: usize, r: usize, c: usize| {
        rows[k].2.iter().any(|&(_, column, colspan, rowspan)| {
            k + rowspan > r && column <= c && c < column + colspan
        })
    };
    let has_own_cell = |r: usize| {
        let mut column = 0;
        while column < columns && (0..r).any(|k| covers(k, r, column)) {
            column += 1;
        }
        column < columns && covers(r, r, column)
    };
    let mut row_tops = vec![top; rows.len() + 1];
    for r in 0..rows.len() {
        row_tops[r + 1] = row_tops[r];

        for k in 0..=r {
            for (&(_, _, _, rowspan), &(_, h)) in rows[k].2.iter().zip(&sizes[k]) {
                if k + rowspan <= r
                    || (k + rowspan - 1 != r && r + 1 < rows.len() && has_own_cell(r + 1))
                {
                    continue;
                }

                row_tops[r + 1] = row_tops[r + 1].max(row_tops[k] + h);
            }
        }

        row_tops[r + 1] += row_spacing;
    }

    row_tops
}

impl<'a> BoxTree<'a> {
    pub(super) fn wrap_table_children(&mut self, item: usize) {
        let is_internal = |s: &ComputedStyle| {
            matches!(
                display_inside(s),
                DisplayInside::TableRowGroup
                    | DisplayInside::TableHeaderGroup
                    | DisplayInside::TableFooterGroup
                    | DisplayInside::TableRow
                    | DisplayInside::TableCell
            )
        };
        let is_table_child = |s: &ComputedStyle| {
            is_internal(s) && display_inside(s) != DisplayInside::TableCell
                || matches!(
                    display_inside(s),
                    DisplayInside::TableColumn | DisplayInside::TableColumnGroup
                )
                || display_outside(s) == DisplayOutside::TableCaption
        };
        let (display, needs_wrapper): (Display, &dyn Fn(&ComputedStyle) -> bool) =
            match display_inside(&self.items[item].style) {
                DisplayInside::TableRow => (Display::TableCell, &|s| {
                    display_inside(s) != DisplayInside::TableCell
                }),
                DisplayInside::Table
                | DisplayInside::TableRowGroup
                | DisplayInside::TableHeaderGroup
                | DisplayInside::TableFooterGroup => (Display::TableRow, &|s| !is_table_child(s)),
                _ => (Display::Table, &is_internal),
            };

        if !self.items[item]
            .children
            .iter()
            .any(|&child| needs_wrapper(&self.items[child].style))
        {
            return;
        }

        let style = self.items[item].style.clone();
        let children = std::mem::take(&mut self.items[item].children);
        let (mut out, mut pending) = (Vec::with_capacity(children.len()), Vec::new());
        for child in children.into_iter().map(Some).chain([None]) {
            if let Some(child) = child.filter(|&child| needs_wrapper(&self.items[child].style)) {
                pending.push(child);
                continue;
            }

            if !pending.is_empty() {
                let mut anonymous = ComputedStyle::anonymous(&style);
                anonymous.layout.display = display;

                let box_ = self.push(ItemContent::Anonymous, Arc::new(anonymous));
                self.items[box_].children = std::mem::take(&mut pending);
                self.wrap_table_children(box_);

                if display == Display::Table
                    && self.items[box_].style.inherited_box.border_collapse
                        == BorderCollapse::Collapse
                {
                    self.collapse_borders(box_);
                }

                out.push(box_);
            }

            out.extend(child);
        }

        self.items[item].children = out;
    }

    fn align_cell_baselines(&mut self, cells: &[(usize, usize, usize, usize)], content_width: f32) {
        let baselines: Vec<(usize, f32)> = cells
            .iter()
            .filter_map(|&(cell, ..)| Some((cell, self.cell_baseline(cell, content_width)?)))
            .collect();
        let Some(row_baseline) = baselines
            .iter()
            .map(|&(_, baseline)| baseline)
            .reduce(f32::max)
        else {
            return;
        };

        for (cell, baseline) in baselines {
            for index in 0..self.items[cell].children.len() {
                let child = self.items[cell].children[index];
                self.items[child].unrounded_layout.location.y += row_baseline - baseline;
            }
        }
    }

    fn cell_baseline(&self, cell: usize, content_width: f32) -> Option<f32> {
        let style = &self.items[cell].style;
        if matches!(
            style.layout.vertical_align,
            VerticalAlign::Top | VerticalAlign::Middle | VerticalAlign::Bottom
        ) {
            return None;
        }

        let taffy_style = TaffyStyle { style };
        let before = taffy_style
            .padding()
            .resolve_or_zero(Some(content_width), resolve_calc_value)
            .top
            + taffy_style
                .border()
                .resolve_or_zero(Some(content_width), resolve_calc_value)
                .top;
        self.first_baseline(cell)
            .map(snap)
            .filter(|&baseline| baseline > before)
    }

    fn table_rows(&self, item: usize) -> Vec<TableRow> {
        let mut rows = Vec::new();
        let display = |i: usize| display_inside(&self.items[i].style);
        for &child in &self.items[item].children {
            match display(child) {
                DisplayInside::TableRowGroup
                | DisplayInside::TableHeaderGroup
                | DisplayInside::TableFooterGroup => {
                    for &row in &self.items[child].children {
                        rows.push((Some(child), Some(row), Vec::new()));
                    }
                }
                DisplayInside::TableRow => rows.push((None, Some(child), Vec::new())),
                _ => rows.push((None, None, vec![(child, 0, 1, 1)])),
            }
        }

        let span_attribute = |cell: usize, name: &str| match self.items[cell].content {
            ItemContent::Element(id) => self.document.dom.nodes[id]
                .element()
                .and_then(|e| e.attribute(name))
                .and_then(|v| v.trim().parse().ok())
                .unwrap_or(1usize)
                .max(1),
            _ => 1,
        };
        let mut covered_rows: Vec<usize> = Vec::new();
        for k in 0..rows.len() {
            if k > 0 && rows[k].0 != rows[k - 1].0 {
                covered_rows.clear();
            }

            let Some(row) = rows[k].1 else { continue };
            let rows_left = rows[k..]
                .iter()
                .take_while(|r| r.0 == rows[k].0 && r.1.is_some())
                .count();
            let mut column = 0;

            for &cell in &self.items[row].children {
                while covered_rows.get(column).is_some_and(|&n| n > 0) {
                    column += 1;
                }

                let (colspan, rowspan) = (
                    span_attribute(cell, "colspan"),
                    span_attribute(cell, "rowspan").min(rows_left),
                );

                if covered_rows.len() < column + colspan {
                    covered_rows.resize(column + colspan, 0);
                }

                covered_rows[column..column + colspan].fill(rowspan);
                rows[k].2.push((cell, column, colspan, rowspan));
                column += colspan;
            }

            for n in &mut covered_rows {
                *n = n.saturating_sub(1);
            }
        }

        rows
    }

    pub(super) fn collapse_borders(&mut self, table: usize) {
        let rows = self.table_rows(table);
        let side = |style: &ComputedStyle, k: usize| {
            let (width, border_style) = match k {
                0 => (style.border.border_top_width, style.border.border_top_style),
                1 => (
                    style.border.border_right_width,
                    style.border.border_right_style,
                ),
                2 => (
                    style.border.border_bottom_width,
                    style.border.border_bottom_style,
                ),
                _ => (
                    style.border.border_left_width,
                    style.border.border_left_style,
                ),
            };
            (
                if matches!(border_style, BorderStyle::None | BorderStyle::Hidden) {
                    0.0
                } else {
                    width
                },
                border_style,
            )
        };
        let cell_at = |r: usize, c: usize| {
            let covering = |k: usize| {
                rows[k].2.iter().find(|&&(_, column, colspan, rowspan)| {
                    k + rowspan > r && column <= c && c < column + colspan
                })
            };
            (0..rows.len().min(r + 1))
                .rev()
                .find_map(covering)
                .map(|&(cell, _, _, _)| cell)
        };
        let table_style = self.items[table].style.clone();
        let mut edges = std::array::from_fn(|k| side(&table_style, k));
        let columns = rows
            .iter()
            .flat_map(|row| &row.2)
            .map(|&(_, column, colspan, _)| column + colspan)
            .max()
            .unwrap_or(0);

        let mut cells = Vec::new();
        for (r, row) in rows.iter().enumerate() {
            for &(cell, column, colspan, rowspan) in &row.2 {
                let cell_style = self.items[cell].style.clone();
                let is_on_edge = [
                    r == 0,
                    r == 0 && column + colspan == columns,
                    r + rowspan == rows.len(),
                    r == 0 && column == 0,
                ];
                let neighbors = [
                    r.checked_sub(1).and_then(|r| cell_at(r, column)),
                    cell_at(r, column + colspan),
                    cell_at(r + rowspan, column),
                    column.checked_sub(1).and_then(|c| cell_at(r, c)),
                ];
                let mut sides = [(0.0f32, BorderStyle::None); 4];
                for k in 0..4 {
                    let mut best = side(&cell_style, k);
                    let other = match neighbors[k] {
                        Some(n) => side(&self.items[n].style, (k + 2) % 4),
                        None => side(&table_style, k),
                    };
                    if other.0 > best.0 {
                        best = other;
                    }

                    if is_on_edge[k] && best.0 > edges[k].0 {
                        edges[k] = best;
                    }

                    sides[k] = best;
                }

                cells.push((cell, sides));
            }
        }

        let scale = self.popup.device.scale;
        let halve = |style: &ComputedStyle,
                     sides: [(f32, BorderStyle); 4],
                     rounds_up: [bool; 4],
                     drops_padding: bool| {
            let mut style = style.clone();
            let width = |k: usize| {
                let extra = if rounds_up[k] { 1.0 / scale } else { 0.0 };
                ((sides[k].0 + extra) / 2.0 * scale).floor() / scale
            };

            (style.border.border_top_width, style.border.border_top_style) = (width(0), sides[0].1);
            (
                style.border.border_right_width,
                style.border.border_right_style,
            ) = (width(1), sides[1].1);
            (
                style.border.border_bottom_width,
                style.border.border_bottom_style,
            ) = (width(2), sides[2].1);
            (
                style.border.border_left_width,
                style.border.border_left_style,
            ) = (width(3), sides[3].1);

            if drops_padding {
                let zero = LengthPercentage::ZERO;
                (
                    style.padding.padding_top,
                    style.padding.padding_right,
                    style.padding.padding_bottom,
                    style.padding.padding_left,
                ) = (zero, zero, zero, zero);
            }

            Arc::new(style)
        };

        for (cell, sides) in cells {
            self.items[cell].style = halve(
                &self.items[cell].style,
                sides,
                [true, false, false, true],
                false,
            );
        }

        self.items[table].style = halve(&table_style, edges, [false, true, true, false], true);
    }

    pub(super) fn compute_table_layout(
        &mut self,
        item: usize,
        inputs: LayoutInput,
    ) -> LayoutOutput {
        let (padding_border, border, specified, column_spacing, row_spacing, is_fixed_layout) = {
            let style = &self.items[item].style;
            let taffy_style = TaffyStyle { style };
            let parent = inputs.parent_size.width;
            let padding = taffy_style
                .padding()
                .resolve_or_zero(parent, resolve_calc_value);
            let border = taffy_style
                .border()
                .resolve_or_zero(parent, resolve_calc_value);
            let padding_border = padding + border;
            let is_content_box = taffy_style.box_sizing() == taffy::BoxSizing::ContentBox;
            let specified = taffy_style
                .size()
                .width
                .maybe_resolve(parent, resolve_calc_value)
                .map(|width| {
                    if is_content_box {
                        width + padding_border.left + padding_border.right
                    } else {
                        width
                    }
                });
            let (column_spacing, row_spacing) =
                if style.inherited_box.border_collapse == BorderCollapse::Collapse {
                    (0.0, 0.0)
                } else {
                    style.inherited_box.border_spacing
                };
            let is_fixed_layout = style.layout.table_layout == TableLayout::Fixed
                && !matches!(style.geometry.width, CssSize::Auto | CssSize::MaxContent);
            (
                padding_border,
                border,
                specified,
                column_spacing,
                row_spacing,
                is_fixed_layout,
            )
        };

        let metrics = if let Some(cached) = self.tables.get(&item) {
            cached.clone()
        } else {
            let rows = self.table_rows(item);
            let columns = rows
                .iter()
                .flat_map(|row| {
                    row.2
                        .iter()
                        .map(|&(_, column, colspan, _)| column + colspan)
                })
                .max()
                .unwrap_or(0);
            let table_columns = if is_fixed_layout {
                TableColumns::Fixed(self.specified_columns(&rows, columns))
            } else {
                let (auto_columns, span_max) = self.auto_columns(&rows, columns, column_spacing);
                TableColumns::Auto(auto_columns, span_max)
            };
            let metrics = Rc::new(TableMetrics {
                rows,
                columns,
                table_columns,
            });
            self.tables.insert(item, metrics.clone());
            metrics
        };

        let rows = &metrics.rows;
        let columns = metrics.columns;
        let table_columns = &metrics.table_columns;
        let fixed = padding_border.left
            + padding_border.right
            + if columns > 0 {
                (columns + 1) as f32 * column_spacing
            } else {
                0.0
            };
        let (sum_min, sum_max) = table_columns.intrinsic_widths();
        let available = match inputs.available_space.width {
            AvailableSpace::Definite(width) => width,
            AvailableSpace::MinContent => sum_min + fixed,
            AvailableSpace::MaxContent => sum_max + fixed,
        };

        let width = match inputs.known_dimensions.width.or(specified) {
            Some(width) => width.max(sum_min + fixed),
            None => available.min(sum_max + fixed).max(sum_min + fixed),
        };

        let (height, candidates) = if inputs.run_mode == RunMode::ComputeSize
            && let Some(known_height) = inputs.known_dimensions.height
        {
            (known_height, OofCandidates::new())
        } else {
            let widths = match table_columns {
                TableColumns::Fixed(specified) => fixed_column_sizes(specified, width - fixed),
                TableColumns::Auto(auto_columns, _) => {
                    auto_column_sizes(auto_columns, width - fixed)
                }
            };
            let start = padding_border.left + column_spacing;
            let mut column_starts = Vec::with_capacity(columns);
            let mut sum = 0.0f32;
            for (c, &w) in widths.iter().enumerate() {
                column_starts.push(start + sum + c as f32 * column_spacing);
                sum += w;
            }
            let content_width =
                width - padding_border.left - padding_border.right - 2.0 * column_spacing;
            let sizes = self.cell_sizes(rows, &widths, column_spacing, content_width);
            let row_tops = row_positions(
                rows,
                &sizes,
                columns,
                padding_border.top + row_spacing,
                row_spacing,
            );
            let candidates = match inputs.run_mode {
                RunMode::PerformLayout => self.place_rows(
                    rows,
                    &sizes,
                    &row_tops,
                    &column_starts,
                    start,
                    row_spacing,
                    content_width,
                ),
                _ => OofCandidates::new(),
            };
            let height = inputs
                .known_dimensions
                .height
                .unwrap_or(row_tops[rows.len()] + padding_border.bottom);
            (height, candidates)
        };

        let mut output = LayoutOutput::from_outer_size(Size { width, height });
        output.oof_candidates = candidates;

        let area = Size {
            width: width - border.left - border.right,
            height: height - border.top - border.bottom,
        };
        output.oof_positioning_area = Some(OofPositioningArea {
            size: area,
            offset: Point {
                x: border.left,
                y: border.top,
            },
        });

        output
    }

    fn specified_columns(&self, rows: &[TableRow], columns: usize) -> Vec<ColumnWidth> {
        let mut widths = vec![ColumnWidth::Auto; columns];
        for &(cell, column, colspan, _) in rows.first().map_or(&[][..], |row| &row.2[..]) {
            let style = &self.items[cell].style;
            let taffy_style = TaffyStyle { style };
            let padding_border = taffy_style
                .padding()
                .resolve_or_zero(None, resolve_calc_value)
                + taffy_style
                    .border()
                    .resolve_or_zero(None, resolve_calc_value);
            let horizontal = padding_border.left + padding_border.right;
            let is_content_box = taffy_style.box_sizing() == taffy::BoxSizing::ContentBox;
            let extra = if is_content_box { horizontal } else { 0.0 };

            let width = match style.geometry.width {
                CssSize::Length(LengthPercentage {
                    length,
                    percentage: None,
                }) if length > 0.0 => ColumnWidth::Length((length + extra) / colspan as f32),
                CssSize::Length(LengthPercentage {
                    length: 0.0,
                    percentage: Some(percentage),
                }) if percentage > 0.0 => {
                    let border_padding = if colspan == 1 { extra } else { 0.0 };
                    ColumnWidth::Percentage(percentage / colspan as f32, border_padding)
                }
                _ => ColumnWidth::Auto,
            };

            for slot in &mut widths[column..column + colspan] {
                if *slot == ColumnWidth::Auto {
                    *slot = width;
                }
            }
        }

        widths
    }

    fn auto_columns(
        &mut self,
        rows: &[TableRow],
        columns: usize,
        column_spacing: f32,
    ) -> (Vec<AutoColumn>, f32) {
        let mut layout = vec![AutoColumn::default(); columns];
        let mut spanning = Vec::new();
        for (c, column_layout) in layout.iter_mut().enumerate() {
            let mut max_contributor = None;
            for row in rows {
                for &(cell, column, colspan, _) in &row.2 {
                    if column != c {
                        continue;
                    }

                    let (min, max) = self.cell_widths(cell);
                    if self.has_content(cell) {
                        column_layout.is_empty = false;
                    }

                    if colspan > 1 {
                        column_layout.min =
                            column_layout.min.max(if max > 0.0 { 1.0 } else { 0.0 });
                        spanning.push((cell, column, colspan, min, max));
                        continue;
                    }

                    column_layout.min = column_layout.min.max(min);
                    if max > column_layout.max {
                        column_layout.max = max;
                        max_contributor = Some(cell);
                    }

                    match self.cell_width(cell) {
                        Some(ColumnWidth::Length(width))
                            if !matches!(column_layout.width, ColumnWidth::Percentage(..)) =>
                        {
                            let replaces = match column_layout.width {
                                ColumnWidth::Length(current) => {
                                    width > current
                                        || width == current && max_contributor == Some(cell)
                                }
                                _ => true,
                            };
                            if replaces {
                                column_layout.width = ColumnWidth::Length(width);
                            }
                        }
                        Some(ColumnWidth::Percentage(percentage, _)) => {
                            let is_wider = match column_layout.width {
                                ColumnWidth::Percentage(current, _) => percentage > current,
                                _ => true,
                            };
                            if percentage > 0.0 && is_wider {
                                column_layout.width = ColumnWidth::Percentage(percentage, 0.0);
                            }
                        }
                        Some(ColumnWidth::Auto) => column_layout.width = ColumnWidth::Auto,
                        _ => {}
                    }
                }
            }
            column_layout.max = column_layout.max.max(column_layout.min);
        }

        for column_layout in &mut layout {
            column_layout.effective_width = column_layout.width;
            column_layout.effective_min = column_layout.min;
            column_layout.effective_max = column_layout.max;
        }

        spanning.reverse();
        spanning.sort_by_key(|&(_, _, colspan, _, _)| colspan);
        let mut span_max = 0.0f32;
        for (cell, column, colspan, min, max) in spanning {
            let width = self
                .cell_width(cell)
                .filter(|width| *width != ColumnWidth::Length(0.0));
            span_max = span_max.max(spread_spanning_cell(
                &mut layout[column..column + colspan],
                width,
                min,
                max,
                column_spacing,
            ));
        }

        (layout, span_max)
    }

    fn cell_width(&self, cell: usize) -> Option<ColumnWidth> {
        let style = &self.items[cell].style;
        let taffy_style = TaffyStyle { style };
        let padding_border = taffy_style
            .padding()
            .resolve_or_zero(None, resolve_calc_value)
            + taffy_style
                .border()
                .resolve_or_zero(None, resolve_calc_value);
        let is_content_box = taffy_style.box_sizing() == taffy::BoxSizing::ContentBox;
        let border_box = |length: f32| {
            if is_content_box {
                length + padding_border.left + padding_border.right
            } else {
                length
            }
        };

        match style.geometry.width {
            CssSize::Length(LengthPercentage {
                length,
                percentage: None,
            }) if length >= 0.0 => {
                let width = border_box(length.min(32760.0));
                Some(ColumnWidth::Length(match style.geometry.max_width {
                    CssSize::Length(LengthPercentage {
                        length: max_width,
                        percentage: None,
                    }) => width.min(border_box(max_width)),
                    _ => width,
                }))
            }
            CssSize::Length(LengthPercentage {
                length: 0.0,
                percentage: Some(percentage),
            }) => Some(ColumnWidth::Percentage(percentage, 0.0)),
            CssSize::Length(_) => Some(ColumnWidth::Auto),
            _ => None,
        }
    }

    fn has_content(&self, cell: usize) -> bool {
        let style = &self.items[cell].style;
        let border = &style.border;
        let has_border = [
            (border.border_top_width, border.border_top_style),
            (border.border_right_width, border.border_right_style),
            (border.border_bottom_width, border.border_bottom_style),
            (border.border_left_width, border.border_left_style),
        ]
        .iter()
        .any(|&(width, border_style)| {
            width > 0.0 && !matches!(border_style, BorderStyle::None | BorderStyle::Hidden)
        });
        let padding = &style.padding;
        let has_padding = [
            padding.padding_top,
            padding.padding_right,
            padding.padding_bottom,
            padding.padding_left,
        ]
        .iter()
        .any(|side| *side != LengthPercentage::ZERO);
        let background = &style.background;
        let has_background = background.background_color.resolve(Rgba::BLACK).alpha > 0.0
            || background
                .background_image
                .iter()
                .any(|image| !matches!(image, Image::None));

        !self.items[cell].children.is_empty() || has_border || has_padding || has_background
    }

    fn cell_widths(&mut self, cell: usize) -> (f32, f32) {
        let measure = |box_tree: &mut Self, space| {
            let mut inputs = layout_input(
                RunMode::ComputeSize,
                Size::NONE,
                Size {
                    width: space,
                    height: AvailableSpace::MaxContent,
                },
                Size::NONE,
            );
            inputs.sizing_mode = SizingMode::ContentSize;
            let width = box_tree
                .compute_child_layout(NodeId::from(cell), inputs)
                .size
                .width;
            (width * 64.0).ceil() / 64.0
        };

        let min = measure(self, AvailableSpace::MinContent);
        let max = measure(self, AvailableSpace::MaxContent);

        let style = &self.items[cell].style;
        let CssSize::Length(LengthPercentage {
            length,
            percentage: None,
        }) = style.geometry.width
        else {
            return (min, max);
        };
        if length <= 0.0 {
            return (min, max);
        }

        let taffy_style = TaffyStyle { style };
        let padding_border = taffy_style
            .padding()
            .resolve_or_zero(None, resolve_calc_value)
            + taffy_style
                .border()
                .resolve_or_zero(None, resolve_calc_value);
        let horizontal = padding_border.left + padding_border.right;
        let content_width = match taffy_style.box_sizing() {
            taffy::BoxSizing::ContentBox => length,
            taffy::BoxSizing::BorderBox => (length - horizontal).max(0.0),
        };

        (min, min.max(content_width + horizontal))
    }

    fn cell_sizes(
        &mut self,
        rows: &[TableRow],
        widths: &[f32],
        column_spacing: f32,
        content_width: f32,
    ) -> Vec<Vec<(f32, f32)>> {
        let mut sizes = Vec::new();
        for (_, _, cells) in rows {
            let mut row = Vec::new();
            for &(cell, column, colspan, _) in cells {
                let width = widths[column..column + colspan].iter().sum::<f32>()
                    + (colspan - 1) as f32 * column_spacing;
                let available = Size {
                    width: AvailableSpace::Definite(width),
                    height: AvailableSpace::MaxContent,
                };
                let parent = Size {
                    width: Some(content_width),
                    height: None,
                };
                let inputs = layout_input(
                    RunMode::ComputeSize,
                    Size {
                        width: Some(width),
                        height: None,
                    },
                    available,
                    parent,
                );
                let height = self
                    .compute_child_layout(NodeId::from(cell), inputs)
                    .size
                    .height;
                row.push((width, height));
            }

            sizes.push(row);
        }

        sizes
    }

    #[allow(clippy::too_many_arguments)]
    fn place_rows(
        &mut self,
        rows: &[TableRow],
        sizes: &[Vec<(f32, f32)>],
        row_tops: &[f32],
        column_starts: &[f32],
        start: f32,
        row_spacing: f32,
        content_width: f32,
    ) -> OofCandidates {
        let mut candidates = OofCandidates::new();
        let mut groups: FxHashMap<usize, (f32, f32)> = FxHashMap::default();
        for (k, (group, row, cells)) in rows.iter().enumerate() {
            let (y, height) = (row_tops[k], row_tops[k + 1] - row_spacing - row_tops[k]);
            let (group_x, group_y) = match group {
                Some(group) => {
                    let slot = groups.entry(*group).or_insert((y, y));
                    slot.1 = y + height;
                    (start, slot.0)
                }
                None => (0.0, 0.0),
            };

            let (row_x, row_y) = match row {
                Some(r) => {
                    let mut layout = Layout::with_order(0);
                    layout.location = Point {
                        x: start - group_x,
                        y: y - group_y,
                    };
                    layout.size = Size {
                        width: content_width,
                        height,
                    };
                    self.items[*r].unrounded_layout = layout;
                    (start, y)
                }
                None => (group_x, group_y),
            };

            for (&(cell, column, _, rowspan), &(width, _)) in cells.iter().zip(&sizes[k]) {
                let span_height = row_tops[k + rowspan] - row_spacing - y;
                let available = Size {
                    width: AvailableSpace::Definite(width),
                    height: AvailableSpace::Definite(span_height),
                };
                let parent = Size {
                    width: Some(content_width),
                    height: None,
                };
                let inputs = layout_input(
                    RunMode::PerformLayout,
                    Size {
                        width: Some(width),
                        height: Some(span_height),
                    },
                    available,
                    parent,
                );
                let mut output = self.compute_child_layout(NodeId::from(cell), inputs);
                let mut layout = Layout::with_order(0);
                layout.location = Point {
                    x: column_starts[column] - row_x,
                    y: y - row_y,
                };
                layout.size = Size {
                    width,
                    height: span_height,
                };
                self.items[cell].unrounded_layout = layout;

                output.oof_candidates.translate(Point {
                    x: column_starts[column],
                    y,
                });
                candidates.append(&mut output.oof_candidates);
            }

            self.align_cell_baselines(cells, content_width);
        }

        for (group, (top, bottom)) in groups {
            let mut layout = Layout::with_order(0);
            layout.location = Point { x: start, y: top };
            layout.size = Size {
                width: content_width,
                height: bottom - top,
            };
            self.items[group].unrounded_layout = layout;
        }

        candidates
    }
}
