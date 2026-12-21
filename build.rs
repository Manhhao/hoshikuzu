use std::env;
use std::fs;
use std::path::Path;

const LINE_HEAD: usize = 0;
const LINE_END: usize = 31;

struct Cell {
    kind: &'static str,
    amount: f32,
    limit: f32,
    em_of_after: bool,
    overhang: Option<f32>,
    step: u8,
    note: u8,
}

impl Default for Cell {
    fn default() -> Cell {
        Cell {
            kind: "None",
            amount: 0.0,
            limit: 0.0,
            em_of_after: false,
            overhang: None,
            step: 0,
            note: 0,
        }
    }
}

impl Cell {
    fn literal(&self) -> String {
        let overhang = match self.overhang {
            Some(overhang) => format!("Some({overhang:?})"),
            None => "None".to_string(),
        };

        format!(
            "TableCell {{ kind: CellKind::{}, amount: {:?}, limit: {:?}, em_of_after: {}, overhang: {overhang}, step: {}, note: {} }}",
            self.kind, self.amount, self.limit, self.em_of_after, self.step, self.note
        )
    }
}

fn parse_csv(text: &str) -> (Vec<String>, Vec<Vec<String>>) {
    let mut rows = Vec::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        let mut fields = Vec::new();
        let mut field = String::new();
        let mut quoted = false;
        let mut chars = line.chars().peekable();

        while let Some(ch) = chars.next() {
            match ch {
                '"' if quoted && chars.peek() == Some(&'"') => {
                    field.push('"');
                    chars.next();
                }
                '"' => quoted = !quoted,
                ',' if !quoted => fields.push(std::mem::take(&mut field)),
                _ => field.push(ch),
            }
        }

        fields.push(field);
        rows.push(fields);
    }

    let header = rows.remove(0);
    (header, rows)
}

fn class_id(name: &str) -> usize {
    match name {
        "line_head" => LINE_HEAD,
        "line_end" => LINE_END,
        _ => name.trim_start_matches("cl-").parse().unwrap(),
    }
}

fn parse_code_point(text: &str) -> u32 {
    u32::from_str_radix(text.trim_start_matches("U+"), 16).unwrap()
}

fn parse_number(text: &str) -> f32 {
    text.parse().unwrap_or(0.0)
}

fn parse_matrix(
    text: &str,
    keep: impl Fn(&[String]) -> bool,
    default: &str,
    parse_cell: impl Fn(&dyn Fn(&str) -> String) -> String,
) -> String {
    let (header, rows) = parse_csv(text);
    let mut matrix = vec![default.to_string(); 32 * 32];
    for row in rows.iter().filter(|row| keep(row)) {
        let column =
            |name: &str| row[header.iter().position(|column| column == name).unwrap()].clone();
        matrix[class_id(&column("before")) * 32 + class_id(&column("after"))] = parse_cell(&column);
    }

    format!("[{}]", matrix.join(", "))
}

fn math_as_ideograph(class: usize) -> usize {
    if class == 17 || class == 18 {
        19
    } else {
        class
    }
}

fn block_classes(
    listed: &[(u32, usize)],
    inferred: &[(u32, u32, usize)],
    name: &str,
    start: u32,
    end: u32,
    inferred_first: bool,
) -> String {
    let mut table = Vec::with_capacity((end - start + 1) as usize);
    for code_point in start..=end {
        let pos = listed.partition_point(|&(cp, _)| cp < code_point);
        let japanese = listed[pos..]
            .iter()
            .take_while(|&&(cp, _)| cp == code_point)
            .find_map(|&(_, class)| (class <= 19).then_some(class));
        let inferred_class = inferred
            .iter()
            .find(|&&(first, last, _)| first <= code_point && code_point <= last)
            .map(|&(_, _, class)| class);
        let class = if inferred_first {
            inferred_class.or(japanese)
        } else {
            japanese.or(inferred_class)
        };
        table.push(class.map_or(0, math_as_ideograph).to_string());
    }
    format!(
        "static {name}: [u8; {}] = [{}];\n",
        table.len(),
        table.join(", ")
    )
}

fn parsed_listed(text: &str) -> Vec<(u32, usize)> {
    let mut classes: Vec<(u32, usize)> = parse_csv(text)
        .1
        .iter()
        .map(|row| (parse_code_point(&row[1]), class_id(&row[0])))
        .collect();
    classes.sort_by_key(|&(code_point, _)| code_point);
    classes
}

fn parsed_inferred(text: &str) -> Vec<(u32, u32, usize)> {
    parse_csv(text)
        .1
        .iter()
        .map(|row| {
            (
                parse_code_point(&row[1]),
                parse_code_point(&row[2]),
                class_id(&row[0]),
            )
        })
        .collect()
}

fn listed_classes(classes: &[(u32, usize)]) -> String {
    let entries: Vec<String> = classes
        .iter()
        .map(|(code_point, class)| format!("({code_point:#x}, {class})"))
        .collect();
    format!(
        "static LISTED_CLASSES: [(u32, u8); {}] = [{}];\n",
        entries.len(),
        entries.join(", ")
    )
}

fn inferred_ranges(ranges: &[(u32, u32, usize)]) -> String {
    let entries: Vec<String> = ranges
        .iter()
        .map(|(first, last, class)| format!("({first:#x}, {last:#x}, {class})"))
        .collect();
    format!(
        "static INFERRED_RANGES: [(u32, u32, u8); {}] = [{}];\n",
        entries.len(),
        entries.join(", ")
    )
}

fn spacing(text: &str) -> String {
    let matrix = parse_matrix(
        text,
        |_| true,
        &Cell::default().literal(),
        |column| {
            Cell {
                kind: match column("kind").as_str() {
                    "space" => "Space",
                    "see_note" => "Note",
                    "impossible" => "Impossible",
                    _ => "Solid",
                },
                amount: parse_number(&column("space_em")),
                em_of_after: column("em_of") == "after",
                overhang: column("ruby_overhang_max_ruby_em").parse().ok(),
                note: column("note").parse().unwrap_or(0),
                ..Cell::default()
            }
            .literal()
        },
    );
    format!("static SPACING: [TableCell; 1024] = {matrix};\n")
}

fn breaks(text: &str) -> String {
    let matrix = parse_matrix(
        text,
        |_| true,
        "Break::Yes",
        |column| match column("opportunity").as_str() {
            "break" => "Break::Yes".to_string(),
            "see_note" => format!("Break::Note({})", column("note").parse::<u8>().unwrap()),
            _ => "Break::No".to_string(),
        },
    );
    format!("static BREAKS: [Break; 1024] = {matrix};\n")
}

fn reduction(text: &str) -> String {
    let methods = ["jlreq", "books"].map(|method| {
        parse_matrix(
            text,
            |row| row[0] == method,
            &Cell::default().literal(),
            |column| {
                Cell {
                    kind: match column("kind").as_str() {
                        "continuous" => "Continuous",
                        "all_or_nothing" => "AllOrNothing",
                        "fixed" => "Fixed",
                        "see_note" => "Note",
                        _ => "None",
                    },
                    amount: parse_number(&column("default_em")),
                    limit: parse_number(&column("min_em")),
                    step: column("priority").parse().unwrap_or(0),
                    note: column("note").parse().unwrap_or(0),
                    ..Cell::default()
                }
                .literal()
            },
        )
    });
    format!(
        "static REDUCTION: [[TableCell; 1024]; 2] = [{}];\n",
        methods.join(", ")
    )
}

fn expansion(text: &str) -> String {
    let matrix = parse_matrix(
        text,
        |_| true,
        &Cell::default().literal(),
        |column| {
            Cell {
                kind: match column("kind").as_str() {
                    "bounded" => "Bounded",
                    "unbounded_last_resort" => "Unbounded",
                    "see_note" => "Note",
                    _ => "None",
                },
                amount: parse_number(&column("default_em")),
                limit: parse_number(&column("max_em")),
                step: column("priority").parse().unwrap_or(0),
                note: column("note").parse().unwrap_or(0),
                ..Cell::default()
            }
            .literal()
        },
    );
    format!("static EXPANSION: [TableCell; 1024] = {matrix};\n")
}

fn main() {
    println!("cargo::rerun-if-changed=data/jlreq");
    let read = |name: &str| fs::read_to_string(format!("data/jlreq/{name}.csv")).unwrap();

    let listed = parsed_listed(&read("classes"));
    let inferred = parsed_inferred(&read("classes-inferred"));
    let tables = [
        listed_classes(&listed),
        inferred_ranges(&inferred),
        block_classes(
            &listed,
            &inferred,
            "CJK_BLOCK_CLASSES",
            0x2000,
            0x33ff,
            false,
        ),
        block_classes(
            &listed,
            &inferred,
            "FULLWIDTH_CLASSES",
            0xff00,
            0xffef,
            true,
        ),
        spacing(&read("spacing")),
        breaks(&read("linebreak")),
        reduction(&read("reduction")),
        expansion(&read("expansion")),
    ];

    let path = Path::new(&env::var("OUT_DIR").unwrap()).join("jlreq_tables.rs");
    fs::write(path, tables.concat()).unwrap();
}
