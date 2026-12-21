const IDEOGRAPHS: [(u32, u32); 20] = [
    (0x2E80, 0x2E99),
    (0x2E9B, 0x2EF3),
    (0x2F00, 0x2FD5),
    (0x3400, 0x4DBF),
    (0x4E00, 0x9FFF),
    (0xFA0E, 0xFA0F),
    (0xFA11, 0xFA11),
    (0xFA13, 0xFA14),
    (0xFA1F, 0xFA1F),
    (0xFA21, 0xFA21),
    (0xFA23, 0xFA24),
    (0xFA27, 0xFA29),
    (0x20000, 0x2A6DF),
    (0x2A700, 0x2B739),
    (0x2B740, 0x2B81D),
    (0x2B820, 0x2CEA1),
    (0x2CEB0, 0x2EBE0),
    (0x2EBF0, 0x2EE5D),
    (0x30000, 0x3134A),
    (0x31350, 0x323AF),
];

pub fn is_counted(ch: char) -> bool {
    matches!(ch,
        '0'..='9' | 'A'..='Z' | 'a'..='z' | '○' | '◯' | '々'..='〇' | '〻' | 'ぁ'..='ゖ' | 'ゝ'..='ゞ'
        | 'ァ'..='ヺ' | 'ー' | '０'..='９' | 'Ａ'..='Ｚ' | 'ａ'..='ｚ' | 'ｦ'..='ﾝ' | '가'..='힣' | 'ㄱ'..='ㆎ')
        || IDEOGRAPHS
            .iter()
            .any(|&(start, end)| (start..=end).contains(&(ch as u32)))
}

#[derive(Default)]
pub struct Counts {
    counted_offsets: Vec<u32>,
    hidden_offsets: Vec<u32>,
    end: u32,
}

impl Counts {
    pub fn new(text: &str, hidden: &[(u32, String)]) -> Counts {
        Counts {
            counted_offsets: text
                .char_indices()
                .filter(|&(_, ch)| is_counted(ch))
                .map(|(offset, _)| offset as u32)
                .collect(),
            hidden_offsets: hidden
                .iter()
                .flat_map(|(offset, text)| {
                    text.chars().filter(|&ch| is_counted(ch)).map(|_| *offset)
                })
                .collect(),
            end: text.len() as u32,
        }
    }

    pub fn total(&self) -> usize {
        self.counted_offsets.len() + self.hidden_offsets.len()
    }

    pub fn count_before(&self, offset: u32) -> usize {
        self.counted_offsets
            .partition_point(|&counted| counted < offset)
            + self.hidden_before(offset)
    }

    pub fn offset_of(&self, count: usize) -> u32 {
        let (mut low, mut high) = (0, self.counted_offsets.len());
        while low < high {
            let middle = (low + high) / 2;
            if middle + self.hidden_before(self.counted_offsets[middle]) < count {
                low = middle + 1;
            } else {
                high = middle;
            }
        }

        self.counted_offsets.get(low).copied().unwrap_or(self.end)
    }

    fn hidden_before(&self, offset: u32) -> usize {
        self.hidden_offsets
            .partition_point(|&hidden| hidden <= offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_include_hidden_text() {
        let counts = Counts::new("一、二三", &[(3, "隠".to_string())]);

        assert_eq!(counts.total(), 4);
        assert_eq!(counts.count_before(0), 0);
        assert_eq!(counts.count_before(3), 2);
        assert_eq!(counts.offset_of(2), 6);
        assert_eq!(counts.offset_of(9), 12);
    }
}
