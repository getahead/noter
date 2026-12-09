//! Signals and topic shifts for the live copilot (`cpt-noter-algo-core-copilot-signals`).
//! Rules decide alone: the local classifier for ambiguous lines is not wired yet, which the
//! spec allows ("rules alone if unavailable").

use noter_protocol::{AudioChannel, OffsetMs};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignalKind {
    Question,
    SpeakerChange,
    Person,
    Date,
    JiraKey,
    Commitment,
}

/// One typed signal, with its confidence and the end of the utterance it came from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Signal {
    pub kind: SignalKind,
    pub confidence: f32,
    pub at: OffsetMs,
}

/// Openers that make a line a question in English, Russian and German.
const QUESTION_OPENERS: &[&str] = &[
    "what",
    "why",
    "how",
    "when",
    "where",
    "who",
    "which",
    "could you",
    "can you",
    "do you",
    "did you",
    "should we",
    "shall we",
    "is it",
    "are we",
    "any thoughts",
    "что",
    "почему",
    "зачем",
    "как",
    "когда",
    "где",
    "кто",
    "какой",
    "какая",
    "можешь",
    "можете",
    "есть ли",
    "warum",
    "wieso",
    "wie",
    "wann",
    "wo",
    "wer",
    "welche",
    "welcher",
    "kannst du",
    "können sie",
    "gibt es",
    "sollen wir",
];

const COMMITMENTS: &[&str] = &[
    "i will",
    "i'll",
    "we will",
    "we'll",
    "let me",
    "i can take",
    "i'll take",
    "я сделаю",
    "сделаю",
    "беру на себя",
    "я возьму",
    "ich werde",
    "ich mache",
    "ich übernehme",
    "wir werden",
];

const DATES: &[&str] = &[
    "today",
    "tomorrow",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "next week",
    "end of",
    "сегодня",
    "завтра",
    "понедельник",
    "вторник",
    "среду",
    "четверг",
    "пятницу",
    "на следующей неделе",
    "heute",
    "morgen",
    "montag",
    "dienstag",
    "mittwoch",
    "donnerstag",
    "freitag",
    "nächste woche",
];

fn words(text: &str) -> String {
    let lower = text.to_lowercase();
    let cleaned: String = lower
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '\'' {
                c
            } else {
                ' '
            }
        })
        .collect();
    format!(
        " {} ",
        cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
    )
}

fn has_phrase(padded: &str, phrases: &[&str]) -> bool {
    phrases.iter().any(|p| padded.contains(&format!(" {p} ")))
}

/// How sure the rules are that `text` asks something: a question mark, an opener or the
/// Russian particle "ли"; `None` when nothing marks it.
pub(crate) fn question(text: &str) -> Option<f32> {
    let trimmed = text.trim_end();
    let padded = words(text);
    let opens = QUESTION_OPENERS
        .iter()
        .any(|p| padded.starts_with(&format!(" {p} ")));
    match (trimmed.ends_with('?'), opens || padded.contains(" ли ")) {
        (true, true) => Some(0.95),
        (true, false) => Some(0.85),
        (false, true) => Some(0.65),
        (false, false) => None,
    }
}

/// A Jira-style key: two or more capitals, a dash, digits (`NOTE-42`).
fn jira_key(text: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .any(|w| match w.split_once('-') {
            Some((p, n)) => {
                p.len() >= 2
                    && p.chars().all(|c| c.is_ascii_uppercase())
                    && !n.is_empty()
                    && n.chars().all(|c| c.is_ascii_digit())
            }
            None => false,
        })
}

/// The typed signals of one confirmed line. `previous` is the channel of the line before it
/// (a speaker change); `people` are the names of those present.
pub(crate) fn detect(
    text: &str,
    channel: AudioChannel,
    previous: Option<AudioChannel>,
    people: &[String],
    at: OffsetMs,
) -> Vec<Signal> {
    let padded = words(text);
    let signal = |kind, confidence| Signal {
        kind,
        confidence,
        at,
    };
    let mut out = Vec::new();
    if let Some(c) = question(text) {
        out.push(signal(SignalKind::Question, c));
    }
    if previous.is_some_and(|p| p != channel) {
        out.push(signal(SignalKind::SpeakerChange, 0.5));
    }
    if people
        .iter()
        .any(|p| !p.is_empty() && padded.contains(&format!(" {} ", p.to_lowercase())))
    {
        out.push(signal(SignalKind::Person, 0.6));
    }
    if has_phrase(&padded, DATES) {
        out.push(signal(SignalKind::Date, 0.6));
    }
    if jira_key(text) {
        out.push(signal(SignalKind::JiraKey, 0.8));
    }
    if has_phrase(&padded, COMMITMENTS) {
        out.push(signal(SignalKind::Commitment, 0.7));
    }
    out
}

/// Below this cosine the rolling window has moved to another topic.
pub(crate) const TOPIC_SHIFT: f32 = 0.75;

pub(crate) fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let norm = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    let n = norm(a) * norm(b);
    if n == 0.0 {
        0.0
    } else {
        dot / n
    }
}

pub(crate) fn topic_shifted(before: &[f32], now: &[f32]) -> bool {
    cosine(before, now) < TOPIC_SHIFT
}

/// Levenshtein distance over characters, for matching a speculative question to its
/// confirmed text.
pub(crate) fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != *cb)).min(row[j] + 1).min(cur + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<SignalKind> {
        detect(text, AudioChannel::Sys, None, &[], OffsetMs(0))
            .into_iter()
            .map(|s| s.kind)
            .collect()
    }

    #[test]
    fn questions_are_found_in_english_russian_and_german() {
        assert_eq!(question("What is the deadline?"), Some(0.95));
        assert_eq!(question("Who owns the acceptance criteria"), Some(0.65));
        assert_eq!(question("Кто отвечает за релиз?"), Some(0.95));
        assert_eq!(question("Готово ли это"), Some(0.65));
        assert_eq!(question("Wann ist der Termin"), Some(0.65));
        assert_eq!(question("so we ship it?"), Some(0.85));
        assert_eq!(question("The build is green."), None);
        // An opener inside a word is not one.
        assert_eq!(question("Whatever works for you."), None);
    }

    #[test]
    fn each_rule_types_its_signal() {
        assert_eq!(
            kinds("I'll take NOTE-42 tomorrow"),
            vec![
                SignalKind::Date,
                SignalKind::JiraKey,
                SignalKind::Commitment
            ]
        );
        assert!(kinds("note-42 is lower case").is_empty());
        let named = detect(
            "Anna had the numbers",
            AudioChannel::Mic,
            Some(AudioChannel::Sys),
            &["Anna".into()],
            OffsetMs(9),
        );
        assert_eq!(named[0].kind, SignalKind::SpeakerChange);
        assert_eq!(named[1].kind, SignalKind::Person);
        assert_eq!(named[1].at, OffsetMs(9));
    }

    #[test]
    fn a_topic_shift_is_a_cosine_below_the_threshold() {
        assert!(!topic_shifted(&[1.0, 0.0], &[1.0, 0.1]));
        assert!(topic_shifted(&[1.0, 0.0], &[0.0, 1.0]));
        assert!(topic_shifted(&[0.0, 0.0], &[1.0, 0.0]));
        // Both sides of the boundary.
        let at = |deg: f32| [deg.to_radians().cos(), deg.to_radians().sin()];
        assert!(!topic_shifted(&at(0.0), &at(41.0)));
        assert!(topic_shifted(&at(0.0), &at(42.0)));
    }

    #[test]
    fn the_topic_shift_boundary_is_a_cosine_of_0_75() {
        let with_cosine = |c: f32| [c, (1.0 - c * c).sqrt()];
        assert!(!topic_shifted(&[1.0, 0.0], &with_cosine(0.76)));
        assert!(topic_shifted(&[1.0, 0.0], &with_cosine(0.74)));
    }

    #[test]
    fn edit_distance_counts_character_edits() {
        assert_eq!(edit_distance("who owns it", "who owns it?"), 1);
        assert_eq!(edit_distance("", "abc"), 3);
        assert_eq!(edit_distance("kitten", "sitting"), 3);
    }
}
