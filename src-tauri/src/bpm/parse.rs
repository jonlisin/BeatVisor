// Turning an OCR line into a BPM number.
//
// Audition prints the tempo as a plain integer next to a "BPM" label. The reader
// accepts either order and insists on the 60–220 window the game actually uses,
// which throws away most OCR noise before it can reach the width model.

fn normalize(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            '０'..='９' => char::from_u32(character as u32 - 0xFF10 + '0' as u32).unwrap_or(character),
            '：' => ':',
            '　' => ' ',
            _ => character,
        })
        .collect()
}

/// Every run of digits with its byte offset in `text`.
fn numbers(text: &str) -> Vec<(u32, usize)> {
    let mut found = Vec::new();
    let mut current = String::new();
    let mut start = 0usize;
    for (offset, character) in text.char_indices() {
        if character.is_ascii_digit() {
            if current.is_empty() {
                start = offset;
            }
            current.push(character);
        } else if !current.is_empty() {
            if let Ok(value) = current.parse::<u32>() {
                found.push((value, start));
            }
            current.clear();
        }
    }
    if let Ok(value) = current.parse::<u32>() {
        found.push((value, start));
    }
    found
}

const BPM_MIN: u32 = 60;
const BPM_MAX: u32 = 220;

/// The plausible tempo in one OCR line, or `None`.
pub fn parse_bpm(raw: &str) -> Option<u32> {
    let text = normalize(raw);
    let upper = text.to_uppercase();
    let candidates = numbers(&text);

    // 1. A number whose run ends just before the "BPM" label ("132 BPM", "BPM:132"
    //    via the reverse case below) wins over anything else on the line.
    if let Some(label) = upper.find("BPM") {
        let before = candidates
            .iter()
            .filter(|(_, at)| *at < label && label - at <= 6)
            .max_by_key(|(_, at)| *at);
        if let Some((value, _)) = before {
            if (BPM_MIN..=BPM_MAX).contains(value) {
                return Some(*value);
            }
        }
        // "BPM 132" / "BPM:132": the number starts within a few bytes after the label.
        let after = candidates
            .iter()
            .filter(|(_, at)| *at >= label && *at - label <= 6)
            .min_by_key(|(_, at)| *at);
        if let Some((value, _)) = after {
            if (BPM_MIN..=BPM_MAX).contains(value) {
                return Some(*value);
            }
        }
    }

    // 2. No label on the line: only an unambiguous in-range number is accepted.
    let mut in_range: Vec<u32> = candidates
        .into_iter()
        .map(|(value, _)| value)
        .filter(|value| (BPM_MIN..=BPM_MAX).contains(value))
        .collect();
    in_range.sort_unstable();
    in_range.dedup();
    match in_range.as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::parse_bpm;

    #[test]
    fn reads_the_label_in_either_order() {
        assert_eq!(parse_bpm("132 BPM"), Some(132));
        assert_eq!(parse_bpm("BPM:132"), Some(132));
        assert_eq!(parse_bpm("bpm 132"), Some(132));
        assert_eq!(parse_bpm("BPM 1 3 2"), None);
    }

    #[test]
    fn ignores_numbers_outside_the_game_range() {
        assert_eq!(parse_bpm("Love Mode BPM 190"), Some(190));
        assert_eq!(parse_bpm("2024 BPM 132"), Some(132));
        assert_eq!(parse_bpm("BPM 250"), None);
        assert_eq!(parse_bpm("BPM 12"), None);
    }

    #[test]
    fn accepts_a_lone_number_without_the_label() {
        assert_eq!(parse_bpm("148"), Some(148));
        assert_eq!(parse_bpm("132 15"), Some(132));
        assert_eq!(parse_bpm("132 148"), None);
    }
}
