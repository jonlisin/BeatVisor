// Turning an OCR line into a BPM number.
//
// Audition prints the tempo as a plain integer next to a "BPM" label. The reader
// accepts either order and insists on the 60–220 window the game actually uses,
// which throws away most OCR noise before it can reach the width model.

fn normalize(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            '０'..='９' => {
                char::from_u32(character as u32 - 0xFF10 + '0' as u32).unwrap_or(character)
            }
            '：' => ':',
            '　' => ' ',
            _ => character,
        })
        .collect()
}

/// Join a number the game printed with letter spacing, e.g. "1 3 8" → "138".
///
/// The countdown banner sets its tempo in a wide, spaced face, and the engine
/// returns the digits as three separate tokens. Only a run of single digits is
/// joined, so "132 15" and "Lv.3 126" keep their words apart.
fn compact(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut run = String::new();
    for token in text.split_whitespace() {
        let mut characters = token.chars();
        let single = matches!((characters.next(), characters.next()), (Some(digit), None) if digit.is_ascii_digit());
        if single {
            run.push_str(token);
            if run.chars().count() >= 3 {
                out.push(std::mem::take(&mut run));
            }
            continue;
        }
        if !run.is_empty() {
            out.push(std::mem::take(&mut run));
        }
        out.push(token.to_string());
    }
    if !run.is_empty() {
        out.push(run);
    }
    out.join(" ")
}

/// Where the tempo unit sits, tolerating the letter the engine swaps at the end
/// ("BPA", "BPÄ", "bp•"): the game only ever prints "BP" as part of "BPM".
fn label_at(upper: &str) -> Option<usize> {
    upper.find("BP")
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

/// The digit a character most likely stands for when the engine misreads the
/// game's small condensed font: a 6 comes back as "E" or "G", a 0 as "O" or "D",
/// an 8 as "B". Anything not on this list is a letter.
fn digit_like(character: char) -> Option<char> {
    Some(match character {
        '0'..='9' => character,
        'O' | 'o' | 'Q' | 'D' => '0',
        'I' | 'l' | 'i' | '|' | '!' | 'J' => '1',
        'Z' | 'z' => '2',
        'A' => '4',
        'S' | 's' => '5',
        'G' | 'b' | 'E' => '6',
        'T' | 't' => '7',
        'B' => '8',
        'g' | 'q' => '9',
        _ => return None,
    })
}

/// Numbers the engine half-misread, e.g. "12E" for 126: a run of two or three
/// digit-like characters holding at least one real digit.
fn fuzzy_numbers(text: &str) -> Vec<(u32, usize)> {
    let mut found = Vec::new();
    let mut current = String::new();
    let mut start = 0usize;
    let mut real_digit = false;
    let settle = |current: &mut String,
                  start: usize,
                  real_digit: &mut bool,
                  found: &mut Vec<(u32, usize)>| {
        if current.len() >= 2 && *real_digit {
            if let Ok(value) = current.parse::<u32>() {
                found.push((value, start));
            }
        }
        current.clear();
        *real_digit = false;
    };
    for (offset, character) in text.char_indices() {
        match digit_like(character) {
            Some(digit) => {
                if current.is_empty() {
                    start = offset;
                }
                if digit == character {
                    real_digit = true;
                }
                current.push(digit);
                if current.len() > 3 {
                    settle(&mut current, start, &mut real_digit, &mut found);
                    start = offset;
                }
            }
            None => settle(&mut current, start, &mut real_digit, &mut found),
        }
    }
    settle(&mut current, start, &mut real_digit, &mut found);
    found
}

/// The longest song the game can load, in minutes: anything above this on a clock
/// line is a score or a level, not a countdown.
const CLOCK_MAX_MINUTES: u32 = 20;

/// One digit read off the clock, repaired the same way as the tempo digits.
fn clock_digit(character: char) -> Option<u32> {
    digit_like(character).and_then(|digit| digit.to_digit(10))
}

/// Two adjacent characters as a two-digit number, or `None` unless at least one of
/// them is a real digit: "O5" is 05, "IS" alone is nothing but letters.
fn clock_pair(first: char, second: char) -> Option<u32> {
    if !first.is_ascii_digit() && !second.is_ascii_digit() {
        return None;
    }
    let tens = clock_digit(first)?;
    let units = clock_digit(second)?;
    Some(tens * 10 + units)
}

/// Seconds left on the song clock the game prints in the corner of its song panel,
/// e.g. "05:31" → 331.
///
/// The clock is the one piece of the in-game picture that states the song is over
/// rather than merely gone: while a match runs it counts down, and it reads 00:00
/// the moment the song ends. Everything that is not shaped like `mm:ss` is ignored,
/// and the minutes are capped so a level or a score cannot pass for a clock.
pub fn parse_clock(raw: &str) -> Option<u32> {
    // The engine pads the colon with spaces ("05 ： 31"), and the digits of the
    // spaced clock face come back one apart ("0 5 ： 3 1"), so the line is read
    // without any whitespace at all.
    let text: String = normalize(raw)
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let characters: Vec<char> = text.chars().collect();
    for (index, separator) in characters.iter().enumerate() {
        if !matches!(separator, ':' | '.' | ';' | '·' | '\'') {
            continue;
        }
        // Seconds: exactly two characters after the separator, spaces allowed
        // around it because the engine sometimes splits "05: 31".
        let seconds: Vec<char> = characters
            .iter()
            .skip(index + 1)
            .filter(|character| !character.is_whitespace())
            .copied()
            .collect();
        if seconds.len() < 2 {
            continue;
        }
        let Some(seconds) = clock_pair(seconds[0], seconds[1]) else {
            continue;
        };
        // Minutes: one or two digits immediately before the separator.
        let mut minutes: Vec<char> = Vec::new();
        let mut cursor = index;
        while cursor > 0 && minutes.len() < 2 {
            cursor -= 1;
            let character = characters[cursor];
            if character.is_whitespace() {
                break;
            }
            if clock_digit(character).is_none() {
                break;
            }
            minutes.push(character);
        }
        if minutes.is_empty() {
            continue;
        }
        minutes.reverse();
        let parsed: Option<u32> = if minutes.len() == 2 {
            clock_pair(minutes[0], minutes[1])
        } else {
            clock_digit(minutes[0])
        };
        let Some(minutes) = parsed else {
            continue;
        };
        if minutes <= CLOCK_MAX_MINUTES && seconds <= 59 {
            return Some(minutes * 60 + seconds);
        }
    }
    None
}

/// The rightmost number in a crop that holds nothing but the tempo digits.
///
/// The song list writes `Lv.6 130 bpm`, so a crop taken in front of the unit can
/// still start a digit or two too far left and catch the level. The tempo is the
/// number nearest the unit, so the rightmost in-range run is the one to keep —
/// which also throws away the half-read fragments (`1`, `30`) the 11 px font
/// produces, because they fall outside the 60–220 window.
pub fn tempo_digits(raw: &str) -> Option<u32> {
    let text = compact(&normalize(raw));
    // Digits the engine read cleanly win: a trailing letter ("130 t", "155t") ends
    // the run, so the number stays whole. Only when no clean run is in the window do
    // the repaired ones count ("12E" → 126).
    if let Some((value, _)) = numbers(&text)
        .into_iter()
        .filter(|(value, _)| (BPM_MIN..=BPM_MAX).contains(value))
        .max_by_key(|(_, at)| *at)
    {
        return Some(value);
    }
    fuzzy_numbers(&text)
        .into_iter()
        .filter(|(value, _)| (BPM_MIN..=BPM_MAX).contains(value))
        .max_by_key(|(_, at)| *at)
        .map(|(value, _)| value)
}

/// The plausible tempo in one OCR line, or `None`.
pub fn parse_bpm(raw: &str) -> Option<u32> {
    let text = compact(&normalize(raw));
    if let Some(value) = labelled_tempo(&text) {
        return Some(value);
    }

    // 2. No label on the line: only an unambiguous in-range number is accepted.
    let mut in_range: Vec<u32> = numbers(&text)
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

/// The tempo stated next to the "BPM" unit, or `None` when the line has no unit.
///
/// A strip that is known to show a labelled readout must not fall back to a bare
/// number: half of "Lv.7 155 BPM" can survive as "7 1", and 71 is inside the
/// game's tempo range, so a fragment would pass for a song's tempo.
pub fn parse_bpm_labelled(raw: &str) -> Option<u32> {
    labelled_tempo(&compact(&normalize(raw)))
}

/// The number the "BPM" label points at, repaired if a digit came back as a
/// letter, and only inside the range the game actually uses.
fn labelled_tempo(text: &str) -> Option<u32> {
    let upper = text.to_uppercase();
    let label = label_at(&upper)?;
    let candidates = numbers(text);
    // 1. A number whose run ends just before the "BPM" label ("132 BPM") wins over
    //    anything else on the line.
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

    // 3. The digits came back with a letter in them ("12E bpm"): repair them and
    //    take the run sitting next to the label, within the game's range.
    let near = fuzzy_numbers(text)
        .into_iter()
        .filter(|(value, at)| {
            (BPM_MIN..=BPM_MAX).contains(value)
                && ((*at < label && label - at <= 6) || (*at >= label && *at - label <= 6))
        })
        .max_by_key(|(_, at)| *at);
    near.map(|(value, _)| value)
}

#[cfg(test)]
mod tests {
    use super::{parse_bpm, parse_bpm_labelled, parse_clock};

    #[test]
    fn reads_the_label_in_either_order() {
        assert_eq!(parse_bpm("132 BPM"), Some(132));
        assert_eq!(parse_bpm("BPM:132"), Some(132));
        assert_eq!(parse_bpm("bpm 132"), Some(132));
        // The countdown banner spaces its digits out ("1 3 8 BPM"), so a run of
        // single digits is one number, not three.
        assert_eq!(parse_bpm("BPM 1 3 2"), Some(132));
    }

    #[test]
    fn ignores_numbers_outside_the_game_range() {
        assert_eq!(parse_bpm("Love Mode BPM 190"), Some(190));
        assert_eq!(parse_bpm("2024 BPM 132"), Some(132));
        assert_eq!(parse_bpm("BPM 250"), None);
        assert_eq!(parse_bpm("BPM 12"), None);
    }

    #[test]
    fn repairs_letters_the_engine_puts_in_digits() {
        assert_eq!(parse_bpm("Lv.3 12E bpm"), Some(126));
        assert_eq!(parse_bpm("Ly.3 128 bpm 的"), Some(128));
        assert_eq!(parse_bpm("BPM 1O8"), Some(108));
        assert_eq!(parse_bpm("PSY Gentleman 12E bpm"), Some(126));
    }

    #[test]
    fn accepts_a_lone_number_without_the_label() {
        assert_eq!(parse_bpm("148"), Some(148));
        assert_eq!(parse_bpm("132 15"), Some(132));
        assert_eq!(parse_bpm("132 148"), None);
    }

    #[test]
    fn a_labelled_read_never_falls_back_to_a_bare_number() {
        // Half of "Lv.7 155 bpm" surviving as "7 1" used to pass for 71, which is
        // inside the tempo range and would have moved the shade.
        assert_eq!(parse_bpm_labelled("7 1"), None);
        assert_eq!(parse_bpm_labelled("、 ' 旧 136 bpm"), Some(136));
        assert_eq!(parse_bpm_labelled("-v.7 155 bpm"), Some(155));
        assert_eq!(parse_bpm_labelled("13E bpm"), Some(136));
        assert_eq!(parse_bpm_labelled("Lv.8 136"), None);
    }

    #[test]
    fn a_crop_of_the_digits_keeps_the_tempo_and_drops_the_level() {
        use super::tempo_digits;
        // What the digit crop in front of the unit actually returns on the song list:
        // a trailing stray character is normal, and the tail of the tempo must not
        // be lost to it.
        assert_eq!(tempo_digits("130 t"), Some(130));
        assert_eq!(tempo_digits("155t"), Some(155));
        assert_eq!(tempo_digits("130 E"), Some(130));
        assert_eq!(tempo_digits("130]"), Some(130));
        // A crop that starts a little too far left catches the level digit; the
        // tempo is the number nearest the unit.
        assert_eq!(tempo_digits("6 130"), Some(130));
        assert_eq!(tempo_digits("5 130E"), Some(130));
        assert_eq!(tempo_digits("0 155"), Some(155));
        // Half a tempo is not a tempo: 13, 30 and a lone 1 all fall outside 60–220,
        // which is what stops a fragment from moving the shade.
        assert_eq!(tempo_digits("13"), None);
        assert_eq!(tempo_digits("30"), None);
        assert_eq!(tempo_digits("1 t"), None);
        assert_eq!(tempo_digits(""), None);
        // Two-digit tempos are real songs, and the level next to them is not one.
        assert_eq!(tempo_digits("6 85"), Some(85));
        assert_eq!(tempo_digits("85t"), Some(85));
    }

    #[test]
    fn reads_the_song_clock() {
        assert_eq!(parse_clock("05:31"), Some(331));
        assert_eq!(parse_clock("00:00"), Some(0));
        assert_eq!(parse_clock("01:05"), Some(65));
        assert_eq!(parse_clock("Remix) (138 bpm) 05:31"), Some(331));
        // Full-width colon and split digits are the shapes the engine returns.
        assert_eq!(parse_clock("05：31"), Some(331));
        assert_eq!(parse_clock("05: 31"), Some(331));
        assert_eq!(parse_clock("05.31"), Some(331));
    }

    #[test]
    fn clock_letters_are_repaired_but_nonsense_is_not() {
        assert_eq!(parse_clock("O5:3I"), Some(331));
        assert_eq!(parse_clock("138 bpm"), None);
        assert_eq!(parse_clock("Lv.3"), None);
        assert_eq!(
            parse_clock("19:00 房间剩余"),
            Some(1140),
            "the room timer is a clock too"
        );
        assert_eq!(parse_clock("88:88"), None, "impossible clock");
    }
}
