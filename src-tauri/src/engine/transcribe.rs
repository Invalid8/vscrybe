use std::ops::{ControlFlow, Range};
use std::path::Path;

use ct2rs::sys::{StorageView, Whisper};
use ct2rs::{ComputeType, Config, Device, WhisperOptions};
use tokenizers::Tokenizer;

use super::features::{FRAMES, LogMel};
use super::transcript::{Segment, Transcript, round2};
use super::{Error, SAMPLE_RATE, decode, models, vad};

pub const DEFAULT_LANGUAGE: &str = "en";
pub const AUTO: &str = "auto";

pub const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    (AUTO, "Auto-detect"),
    ("fr", "French"),
    ("es", "Spanish"),
    ("pt", "Portuguese"),
    ("de", "German"),
    ("it", "Italian"),
    ("nl", "Dutch"),
    ("ar", "Arabic"),
    ("sw", "Swahili"),
    ("yo", "Yoruba"),
    ("ha", "Hausa"),
    ("hi", "Hindi"),
    ("ru", "Russian"),
    ("tr", "Turkish"),
    ("zh", "Chinese"),
    ("ja", "Japanese"),
];

pub fn is_language(code: &str) -> bool {
    LANGUAGES.iter().any(|(c, _)| *c == code)
}

type Letters = &'static [std::ops::RangeInclusive<char>];

const LATIN: Letters = &['A'..='Z', 'a'..='z', '\u{aa}'..='\u{aa}', '\u{ba}'..='\u{ba}', '\u{c0}'..='\u{24f}', '\u{1e00}'..='\u{1eff}'];
const HAN: std::ops::RangeInclusive<char> = '\u{3400}'..='\u{9fff}';

const SCRIPTS: &[(&str, Letters)] = &[
    ("en", &[]),
    ("fr", &[]),
    ("es", &[]),
    ("pt", &[]),
    ("de", &[]),
    ("it", &[]),
    ("nl", &[]),
    ("sw", &[]),
    ("yo", &[]),
    ("ha", &[]),
    ("tr", &[]),
    ("ar", &['\u{600}'..='\u{6ff}', '\u{750}'..='\u{77f}', '\u{8a0}'..='\u{8ff}', '\u{fb50}'..='\u{fdff}', '\u{fe70}'..='\u{feff}']),
    ("hi", &['\u{900}'..='\u{97f}', '\u{a8e0}'..='\u{a8ff}']),
    ("ru", &['\u{400}'..='\u{52f}']),
    ("zh", &[HAN]),
    ("ja", &['\u{3040}'..='\u{30ff}', HAN]),
];

fn fits_script(text: &str, language: &str) -> bool {
    let Some((_, own)) = SCRIPTS.iter().find(|(code, _)| *code == language) else { return true };
    text.chars().filter(|c| c.is_alphabetic()).all(|c| LATIN.iter().chain(own.iter()).any(|r| r.contains(&c)))
}

const RATE: usize = SAMPLE_RATE as usize;
const FRAME: usize = vad::CHUNK;
const SPEECH_ON: f32 = 0.5;
const SPEECH_OFF: f32 = 0.35;
const MAX_CHUNK: usize = 30 * RATE;
const MIN_CUT: usize = 20 * RATE;
const BRIDGE: usize = 2 * RATE;
const MERGE_GAP: usize = 5 * RATE;
const PAD: usize = RATE * 3 / 10;
const MIN_ADVANCE: usize = RATE;
const BEAM_SIZE: usize = 5;
const TEMPERATURES: [f32; 6] = [0.0, 0.2, 0.4, 0.6, 0.8, 1.0];
const COMPRESSION_LIMIT: f64 = 2.4;
const LOG_PROB_LIMIT: f32 = -1.0;
const NO_SPEECH_LIMIT: f32 = 0.6;
const SHORT_BURST: usize = RATE * 3 / 2;
const PROMPT_TOKENS: usize = 223;

const PHANTOMS: &[(&str, &[&str])] = &[(
    "en",
    &["you", "thank you", "thank you very much", "thanks", "thanks for watching", "thank you for watching", "shh", "shhh"],
)];

fn is_phantom(text: &str, language: &str) -> bool {
    let words: String = text.chars().filter(|c| c.is_alphanumeric() || c.is_whitespace()).collect();
    let words = words.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    PHANTOMS.iter().any(|(code, phrases)| *code == language && phrases.contains(&words.as_str()))
}

struct Attempt {
    pieces: Vec<Piece>,
    avg_log_prob: f32,
    no_speech_prob: f32,
    loops: bool,
    fits_script: bool,
}

impl Attempt {
    fn is_silence(&self) -> bool {
        self.no_speech_prob > NO_SPEECH_LIMIT && self.avg_log_prob < LOG_PROB_LIMIT
    }

    fn is_good(&self) -> bool {
        self.is_plausible() && self.avg_log_prob >= LOG_PROB_LIMIT
    }

    fn is_plausible(&self) -> bool {
        !self.loops && self.fits_script
    }

    fn is_confident_speech(&self) -> bool {
        self.no_speech_prob < NO_SPEECH_LIMIT && self.is_good()
    }
}

pub struct Engine {
    whisper: Whisper,
    tokenizer: Tokenizer,
    log_mel: LogMel,
    first_timestamp: u32,
    end_of_text: u32,
    pub model: String,
}

impl Engine {
    pub fn load(model: &str) -> Result<Self, String> {
        let folder = models::ensure(model)?;
        let failed = |e: &dyn std::fmt::Display| format!("Couldn't load the {} model: {e}", models::label(model));
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).div_ceil(2);
        let config = Config {
            device: Device::CPU,
            compute_type: ComputeType::INT8,
            num_threads_per_replica: threads,
            ..Default::default()
        };
        let whisper = Whisper::new(&folder, config).map_err(|e| failed(&e))?;
        let tokenizer = Tokenizer::from_file(folder.join("tokenizer.json")).map_err(|e| failed(&e))?;
        let id = |token: &str| tokenizer.token_to_id(token).ok_or_else(|| failed(&format!("no {token} token")));
        Ok(Self {
            first_timestamp: id("<|notimestamps|>")? + 1,
            end_of_text: id("<|endoftext|>")?,
            log_mel: LogMel::load(&folder, whisper.n_mels())?,
            whisper,
            tokenizer,
            model: model.into(),
        })
    }

    pub fn transcribe(
        &self,
        path: &Path,
        language: &str,
        words: &str,
        on_progress: &mut dyn FnMut(f64) -> ControlFlow<()>,
    ) -> Result<Transcript, Error> {
        let samples = decode(path)?;
        let duration = samples.len() as f64 / RATE as f64;
        let probabilities = vad::speech_probabilities(&samples);
        let speech = speech_frames(&probabilities);
        let chunks = speech_chunks(&speech, &probabilities, samples.len());
        let language = match (language, chunks.first()) {
            (AUTO, Some(first)) => self.detect(&samples[first.clone()]).map_err(Error::Transcription)?,
            (AUTO, None) => DEFAULT_LANGUAGE.to_string(),
            (code, _) => code.to_string(),
        };
        let prompt = self.prompt(words, &language).map_err(Error::Transcription)?;
        let mut segments = Vec::new();
        for chunk in chunks {
            let mut seek = chunk.start;
            while seek < chunk.end {
                let window = &samples[seek..chunk.end];
                let done = (seek as f64 / samples.len() as f64).min(1.0);
                let decoded = self.decode_window(window, &prompt, &language, &mut || on_progress(done));
                let ControlFlow::Continue(attempt) = decoded.map_err(Error::Transcription)? else {
                    return Err(Error::Interrupted);
                };
                let resumed = seek > chunk.start;
                let (mut found, consumed) = if attempt.is_silence() || (resumed && !attempt.is_confident_speech()) {
                    (Vec::new(), window.len())
                } else {
                    advance(&attempt.pieces, seek..chunk.end, &speech)
                };
                let doubtful = attempt.no_speech_prob > NO_SPEECH_LIMIT || chunk.len() < SHORT_BURST;
                found.retain(|s| s.text.chars().any(char::is_alphanumeric) && !(doubtful && is_phantom(&s.text, &language)));
                let offset = seek as f64 / RATE as f64;
                segments.extend(found.into_iter().map(|s| Segment {
                    start: round2(offset + s.start),
                    end: round2(offset + s.end),
                    text: s.text,
                }));
                seek += consumed;
                if on_progress((seek as f64 / samples.len() as f64).min(1.0)).is_break() {
                    return Err(Error::Interrupted);
                }
            }
        }
        Ok(Transcript { language, duration: round2(duration), segments })
    }

    fn detect(&self, audio: &[f32]) -> Result<String, String> {
        let mut features = self.log_mel.compute(audio);
        let view = StorageView::new(&[1, self.log_mel.n_mels, FRAMES], &mut features, Device::CPU).map_err(|e| e.to_string())?;
        let detected = self.whisper.detect_language(&view).map_err(|e| e.to_string())?;
        let best = detected.into_iter().next().and_then(|d| d.into_iter().next()).ok_or("no language detected")?;
        Ok(best.language.trim_start_matches("<|").trim_end_matches("|>").to_string())
    }

    fn prompt(&self, words: &str, language: &str) -> Result<Vec<String>, String> {
        let words = words.trim();
        let mut prompt = Vec::new();
        if !words.is_empty() {
            let encoding = self.tokenizer.encode(format!(" {words}"), false).map_err(|e| e.to_string())?;
            let tokens = encoding.get_tokens();
            prompt.push("<|startofprev|>".to_string());
            prompt.extend_from_slice(&tokens[tokens.len().saturating_sub(PROMPT_TOKENS)..]);
        }
        prompt.extend(["<|startoftranscript|>".to_string(), format!("<|{language}|>"), "<|transcribe|>".into()]);
        Ok(prompt)
    }

    fn decode_window(
        &self,
        audio: &[f32],
        prompt: &[String],
        language: &str,
        keep_going: &mut dyn FnMut() -> ControlFlow<()>,
    ) -> Result<ControlFlow<(), Attempt>, String> {
        let mut features = self.log_mel.compute(audio);
        let view = StorageView::new(&[1, self.log_mel.n_mels, FRAMES], &mut features, Device::CPU).map_err(|e| e.to_string())?;
        let encoded = self.whisper.encode(&view, false).map_err(|e| e.to_string())?;
        let prompt = [prompt.to_vec()];
        let mut failed = Vec::new();
        for temperature in TEMPERATURES {
            if temperature > 0.0 && keep_going().is_break() {
                return Ok(ControlFlow::Break(()));
            }
            let options = WhisperOptions {
                beam_size: if temperature == 0.0 { BEAM_SIZE } else { 1 },
                sampling_temperature: if temperature == 0.0 { 1.0 } else { temperature },
                sampling_topk: if temperature == 0.0 { 1 } else { 0 },
                return_scores: true,
                return_no_speech_prob: true,
                ..Default::default()
            };
            let result = self.whisper.generate(&encoded, &prompt, &options).map_err(|e| e.to_string())?;
            let result = result.into_iter().next().ok_or("Whisper returned no result")?;
            let ids = result.sequences_ids.into_iter().next().unwrap_or_default();
            let length = ids.len() as f32;
            let score = result.scores.first().copied().unwrap_or(f32::NEG_INFINITY);
            let pieces = self.pieces(ids)?;
            let attempt = Attempt {
                avg_log_prob: score * length / (length + 1.0),
                no_speech_prob: result.no_speech_prob,
                loops: loops(&pieces),
                fits_script: fits_script(&text_of(&pieces), language),
                pieces,
            };
            if attempt.is_silence() || attempt.is_good() {
                return Ok(ControlFlow::Continue(attempt));
            }
            failed.push(attempt);
        }
        let best = failed.into_iter().max_by(|a, b| a.is_plausible().cmp(&b.is_plausible()).then(a.avg_log_prob.total_cmp(&b.avg_log_prob)));
        Ok(ControlFlow::Continue(best.expect("every window is decoded at least once")))
    }

    fn pieces(&self, ids: Vec<usize>) -> Result<Vec<Piece>, String> {
        let mut pieces = Vec::new();
        let mut text: Vec<u32> = Vec::new();
        for id in ids.into_iter().map(|id| id as u32) {
            if id < self.end_of_text {
                text.push(id);
                continue;
            }
            if !text.is_empty() {
                pieces.push(Piece::Text(self.tokenizer.decode(&text, true).map_err(|e| e.to_string())?));
                text.clear();
            }
            if id >= self.first_timestamp {
                pieces.push(Piece::Time(f64::from(id - self.first_timestamp) * 0.02));
            }
        }
        if !text.is_empty() {
            pieces.push(Piece::Text(self.tokenizer.decode(&text, true).map_err(|e| e.to_string())?));
        }
        Ok(pieces)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Piece {
    Time(f64),
    Text(String),
}

fn speech_frames(probabilities: &[f32]) -> Vec<bool> {
    let mut speaking = false;
    probabilities
        .iter()
        .map(|p| {
            speaking = *p >= if speaking { SPEECH_OFF } else { SPEECH_ON };
            speaking
        })
        .collect()
}

fn speech_chunks(speech: &[bool], probabilities: &[f32], length: usize) -> Vec<Range<usize>> {
    let mut regions: Vec<Range<usize>> = Vec::new();
    for (i, _) in speech.iter().enumerate().filter(|(_, s)| **s) {
        let (start, end) = ((i * FRAME).saturating_sub(PAD), ((i + 1) * FRAME + PAD).min(length));
        match regions.last_mut() {
            Some(last) if start <= last.end + BRIDGE => last.end = end,
            _ => regions.push(start..end),
        }
    }
    regions.retain(|r| r.len() >= RATE / 4);

    let mut chunks: Vec<Range<usize>> = Vec::new();
    for region in regions {
        if let Some(last) = chunks.last_mut()
            && region.start - last.end <= MERGE_GAP
            && region.end - last.start <= MAX_CHUNK
        {
            last.end = region.end;
            continue;
        }
        let mut start = region.start;
        while region.end - start > MAX_CHUNK {
            let cut = quietest(probabilities, start + MIN_CUT, start + MAX_CHUNK);
            chunks.push(start..cut);
            start = cut;
        }
        chunks.push(start..region.end);
    }
    chunks
}

fn text_of(pieces: &[Piece]) -> String {
    pieces.iter().filter_map(|p| if let Piece::Text(t) = p { Some(t.as_str()) } else { None }).collect()
}

fn loops(pieces: &[Piece]) -> bool {
    let runaway_line = segments_from(pieces, f64::INFINITY).iter().any(|s| compression_ratio(&s.text) > COMPRESSION_LIMIT);
    let cut_off = matches!(pieces.last(), Some(Piece::Text(t)) if !t.trim().is_empty());
    runaway_line || (cut_off && compression_ratio(&text_of(pieces)) > COMPRESSION_LIMIT)
}

fn compression_ratio(text: &str) -> f64 {
    let bytes = text.trim().as_bytes();
    if bytes.is_empty() {
        return 0.0;
    }
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let compressed = std::io::Write::write_all(&mut encoder, bytes).and_then(|()| encoder.finish());
    compressed.map_or(0.0, |c| bytes.len() as f64 / c.len().max(1) as f64)
}

fn advance(pieces: &[Piece], window: Range<usize>, speech: &[bool]) -> (Vec<Segment>, usize) {
    let length = window.len() as f64 / RATE as f64;
    let mut segments = segments_from(pieces, length);
    let closed = pieces.windows(2).rev().find_map(|pair| match pair {
        [Piece::Text(t), Piece::Time(end)] if !t.trim().is_empty() => Some(*end),
        _ => None,
    });
    let open = matches!(pieces.last(), Some(Piece::Text(t)) if !t.trim().is_empty());
    let Some(end) = closed else { return (segments, window.len()) };
    let resume_at = ((end * RATE as f64) as usize).min(window.len());
    if resume_at < MIN_ADVANCE || window.len() - resume_at < MIN_ADVANCE {
        return (segments, window.len());
    }
    let rest = ((window.start + resume_at) / FRAME).min(speech.len())..window.end.div_ceil(FRAME).min(speech.len());
    let unheard = speech[rest].iter().filter(|s| **s).count();
    if !open && unheard * FRAME < RATE / 2 {
        return (segments, window.len());
    }
    if open {
        segments.pop();
    }
    (segments, resume_at)
}

fn quietest(probabilities: &[f32], from: usize, to: usize) -> usize {
    let (first, last) = (from / FRAME, (to / FRAME).min(probabilities.len()));
    let frame = (first..last).min_by(|a, b| probabilities[*a].total_cmp(&probabilities[*b])).unwrap_or(first);
    frame * FRAME
}

pub fn segments_from(pieces: &[Piece], length: f64) -> Vec<Segment> {
    let mut segments = Vec::new();
    let mut start: Option<f64> = None;
    let mut text = String::new();
    let flush = |start: f64, end: f64, text: &mut String, segments: &mut Vec<Segment>| {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            segments.push(Segment { start, end: end.max(start), text: trimmed.to_string() });
        }
        text.clear();
    };
    for piece in pieces {
        match piece {
            Piece::Text(t) => text.push_str(t),
            Piece::Time(time) => match start {
                Some(s) if !text.trim().is_empty() => {
                    flush(s, time.min(length), &mut text, &mut segments);
                    start = None;
                }
                _ => {
                    text.clear();
                    start = Some(time.min(length));
                }
            },
        }
    }
    flush(start.unwrap_or(0.0), length, &mut text, &mut segments);
    segments
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(time: f64) -> Piece {
        Piece::Time(time)
    }

    fn w(text: &str) -> Piece {
        Piece::Text(text.into())
    }

    #[test]
    fn timestamps_bracket_segments() {
        let s = segments_from(&[t(0.0), w(" Hello there."), t(2.4), t(2.4), w(" How are you?"), t(5.0), t(5.2), w(" Trailing")], 8.0);
        assert_eq!(s.len(), 3);
        assert_eq!((s[0].start, s[0].end, s[0].text.as_str()), (0.0, 2.4, "Hello there."));
        assert_eq!((s[1].start, s[1].end, s[1].text.as_str()), (2.4, 5.0, "How are you?"));
        assert_eq!((s[2].start, s[2].end, s[2].text.as_str()), (5.2, 8.0, "Trailing"));
    }

    #[test]
    fn timestamps_past_the_audio_are_capped_at_its_end() {
        let s = segments_from(&[t(0.0), w(" Send the account."), t(23.0), t(26.0), w(" Yeah."), t(27.0)], 25.5);
        assert_eq!((s[0].start, s[0].end), (0.0, 23.0));
        assert_eq!((s[1].start, s[1].end), (25.5, 25.5));
        let s = segments_from(&[t(0.0), w(" Yes."), t(10.0)], 6.54);
        assert_eq!((s[0].start, s[0].end), (0.0, 6.54));
    }

    #[test]
    fn known_hallucinations_match_whatever_their_punctuation() {
        assert!(is_phantom(" Thank you.", "en"));
        assert!(is_phantom("Thanks for watching!", "en"));
        assert!(is_phantom("You", "en"));
        assert!(!is_phantom("Thank you.", "fr"));
        assert!(!is_phantom("Okay.", "en"));
        assert!(!is_phantom("Thank you for the results.", "en"));
    }

    #[test]
    fn letters_from_another_script_do_not_fit_the_language() {
        assert!(!fits_script("And so my fellow Americans,ись not what your country", "en"));
        assert!(fits_script("Ẹ kú àárọ̀, ṣé dáadáa ni?", "yo"));
        assert!(fits_script("Ça coûte 5 €, d'accord?", "fr"));
        assert!(fits_script("Привет, Lagos!", "ru"));
        assert!(!fits_script("Привет", "en"));
        assert!(fits_script("你好 hello", "zh"));
        assert!(fits_script("Γειά σου", "el"));
    }

    #[test]
    fn plain_output_is_one_segment() {
        let s = segments_from(&[w(" Just text.")], 3.0);
        assert_eq!((s[0].start, s[0].end, s[0].text.as_str()), (0.0, 3.0, "Just text."));
        assert!(segments_from(&[t(0.0), t(1.0)], 1.0).is_empty());
    }

    fn frames(seconds: f64) -> usize {
        (seconds * RATE as f64) as usize / FRAME
    }

    fn talk(pattern: &[(bool, f64)]) -> (Vec<bool>, Vec<f32>) {
        let speech: Vec<bool> = pattern.iter().flat_map(|(on, seconds)| std::iter::repeat_n(*on, frames(*seconds))).collect();
        let probabilities = speech.iter().map(|s| if *s { 0.9 } else { 0.05 }).collect();
        (speech, probabilities)
    }

    fn chunks_of(pattern: &[(bool, f64)]) -> Vec<Range<usize>> {
        let (speech, probabilities) = talk(pattern);
        speech_chunks(&speech, &probabilities, speech.len() * FRAME)
    }

    #[test]
    fn speech_starts_above_the_upper_mark_and_holds_until_the_lower_one() {
        assert_eq!(speech_frames(&[0.4, 0.6, 0.4, 0.36, 0.3, 0.45, 0.5]), [false, true, true, true, false, false, true]);
    }

    #[test]
    fn silence_has_no_chunks_and_long_speech_is_split() {
        assert!(chunks_of(&[(false, 10.0)]).is_empty());
        let chunks = chunks_of(&[(false, 5.0), (true, 70.0), (false, 5.0)]);
        assert!(chunks.len() >= 3, "{chunks:?}");
        assert!(chunks.iter().all(|c| c.len() <= MAX_CHUNK));
        assert!(chunks[0].start >= 4 * RATE);
        assert!(chunks.windows(2).all(|w| w[0].end <= w[1].start));
    }

    #[test]
    fn nearby_speech_shares_a_chunk_and_long_gaps_split() {
        assert_eq!(chunks_of(&[(true, 3.0), (false, 1.0), (true, 3.0), (false, 10.0), (true, 3.0)]).len(), 2);
    }

    #[test]
    fn decoding_resumes_where_the_model_stopped_while_speech_remains() {
        let (speech, _) = talk(&[(true, 20.0)]);
        let (segments, consumed) = advance(&[t(0.0), w(" Only the start."), t(2.0)], 0..20 * RATE, &speech);
        assert_eq!(segments.len(), 1);
        assert_eq!(consumed, 2 * RATE);
    }

    #[test]
    fn a_window_that_ends_in_silence_is_finished() {
        let (speech, _) = talk(&[(false, 10.0), (true, 4.0), (false, 16.0)]);
        let window = 10 * RATE..30 * RATE;
        let (_, consumed) = advance(&[t(0.0), w(" Short."), t(4.0)], window.clone(), &speech);
        assert_eq!(consumed, window.len());
    }

    #[test]
    fn an_unfinished_segment_is_dropped_and_decoded_again() {
        let (speech, _) = talk(&[(true, 20.0)]);
        let (segments, consumed) = advance(&[t(0.0), w(" Done."), t(3.0), t(3.0), w(" Cut off")], 0..20 * RATE, &speech);
        assert_eq!(segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["Done."]);
        assert_eq!(consumed, 3 * RATE);
    }

    #[test]
    fn a_line_that_repeats_itself_is_a_loop() {
        let take = " And so, my fellow Americans, ask not what your country can do for you, ask what you can do for your country.";
        assert!(!loops(&[t(0.0), w(take), t(11.0), t(12.0), w(take), t(22.9)]), "two takes of the same sentence are speech");
        assert!(loops(&[t(0.0), w(&" Undesign it,".repeat(40))]));
        assert!(loops(&[t(0.0), w(&" Undesign it,".repeat(40)), t(5.9)]));
        assert!(loops(&[t(0.0), w(take), t(11.0), t(11.0), w(take), t(18.0), t(18.0), w(take)]), "cut off while repeating");
    }

    #[test]
    fn repetition_compresses_far_better_than_speech() {
        assert!(compression_ratio(&"undesign it, ".repeat(40)) > COMPRESSION_LIMIT);
        assert!(compression_ratio("So once they say shop online now, you go and link it to the available stores.") < COMPRESSION_LIMIT);
    }
}
