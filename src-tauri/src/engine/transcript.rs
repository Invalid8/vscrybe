use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Transcript {
    pub language: String,
    pub duration: f64,
    pub segments: Vec<Segment>,
}

impl Transcript {
    pub fn text(&self) -> String {
        self.segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(" ")
    }

    pub fn timestamped(&self) -> String {
        self.segments.iter().map(|s| format!("[{}] {}", clock(s.start), s.text)).collect::<Vec<_>>().join("\n")
    }

    pub fn srt(&self) -> String {
        let cue = |(i, s): (usize, &Segment)| format!("{}\n{} --> {}\n{}\n", i + 1, cue_time(s.start, ','), cue_time(s.end, ','), s.text);
        self.segments.iter().enumerate().map(cue).collect::<Vec<_>>().join("\n")
    }

    pub fn vtt(&self) -> String {
        let cue = |s: &Segment| format!("{} --> {}\n{}\n", cue_time(s.start, '.'), cue_time(s.end, '.'), s.text);
        std::iter::once("WEBVTT\n".to_string()).chain(self.segments.iter().map(cue)).collect::<Vec<_>>().join("\n")
    }

    pub fn json(&self) -> String {
        serde_json::to_string(self).expect("a transcript always serializes")
    }
}

fn cue_time(seconds: f64, separator: char) -> String {
    let millis = (seconds.max(0.0) * 1000.0).round() as u64;
    let (hours, minutes, secs, millis) = (millis / 3_600_000, millis / 60_000 % 60, millis / 1000 % 60, millis % 1000);
    format!("{hours:02}:{minutes:02}:{secs:02}{separator}{millis:03}")
}

pub fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let (hours, minutes, secs) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{secs:02}") } else { format!("{minutes}:{secs:02}") }
}

pub fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_formats_minutes_and_hours() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(11.9), "0:11");
        assert_eq!(clock(3725.0), "1:02:05");
    }

    #[test]
    fn text_and_timestamped() {
        let t = Transcript {
            language: "en".into(),
            duration: 70.0,
            segments: vec![
                Segment { start: 0.0, end: 2.0, text: "Hello.".into() },
                Segment { start: 65.0, end: 70.0, text: "Bye.".into() },
            ],
        };
        assert_eq!(t.text(), "Hello. Bye.");
        assert_eq!(t.timestamped(), "[0:00] Hello.\n[1:05] Bye.");
    }

    fn sample() -> Transcript {
        Transcript {
            language: "en".into(),
            duration: 3725.5,
            segments: vec![
                Segment { start: 0.0, end: 2.5, text: "Hello.".into() },
                Segment { start: 3721.04, end: 3725.5, text: "Bye.".into() },
            ],
        }
    }

    #[test]
    fn srt_numbers_cues_with_comma_milliseconds() {
        assert_eq!(sample().srt(), "1\n00:00:00,000 --> 00:00:02,500\nHello.\n\n2\n01:02:01,040 --> 01:02:05,500\nBye.\n");
    }

    #[test]
    fn vtt_has_a_header_and_dot_milliseconds() {
        assert_eq!(sample().vtt(), "WEBVTT\n\n00:00:00.000 --> 00:00:02.500\nHello.\n\n01:02:01.040 --> 01:02:05.500\nBye.\n");
    }

    #[test]
    fn json_round_trips() {
        let t = sample();
        assert_eq!(serde_json::from_str::<Transcript>(&t.json()).unwrap(), t);
        assert!(t.json().starts_with(r#"{"language":"en","duration":3725.5,"segments":[{"start":0.0"#));
    }
}
