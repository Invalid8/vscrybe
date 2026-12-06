# Changelog

All notable changes are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
and the project uses [Semantic Versioning](https://semver.org).

## [Unreleased]

## [0.4.0] - 2026-12-06

<!-- banner: Words to expect | words-to-expect -->
Tell VScrybe the names, places and terms your notes use, and Whisper spells them your way. Find it under Settings →
Words to expect, or pass `--prompt` on the command line.

### Added
- **Words to expect**: list the names, places and terms your notes use under Settings → Words to expect (or pass
  `--prompt` to `vscrybe transcribe`), and Whisper spells them your way.
- **Command line**: `vscrybe transcribe --format srt voice-note.ogg` writes subtitles instead of plain text. Use `vtt`
  for WebVTT, or `json` for the language, duration and timed segments. `--out-dir <folder>` writes the transcripts
  into another folder, keeping the layout of the folders you gave it.
- **What's new**: after an update that adds features, a small notice in the corner says what's new and links to the
  changelog on the website. Updates with fixes only stay quiet.

### Changed
- **Speech detection**: speech is found with the Silero voice activity model instead of a loudness threshold, so room
  noise and music between sentences are skipped instead of being sent to Whisper.
- **Speed**: a stretch that Whisper has to retry is no longer encoded again for every retry, so difficult audio
  finishes sooner.

### Fixed
- **Transcription**: a note that says the same thing twice could lose its first 20 seconds, or come out garbled,
  because the repetition was mistaken for Whisper looping. Repeated speech is now kept, and a stretch is never dropped
  just because every retry looked doubtful.
- **Transcription**: letters from another alphabet (such as Cyrillic in an English note) no longer slip into
  transcripts when Whisper retries a stretch.

## [0.3.1] - 2026-11-07

### Added
- **Command line**: `vscrybe transcribe` shows progress: an updating line in a terminal, or a plain line every 10% or
  30 seconds when stderr goes to a pipe or log. Each file ends with how long the audio was and how long it took, which
  is also written to `vscrybe.log`.
- **Command line**: `--stdout` with several files puts a `==> file <==` header above each transcript.

### Fixed
- **Transcription**: Whisper's stock phrases ("Thank you.", "You", "Shh.") no longer appear as lines in quiet or noisy
  stretches, and lines with no words at all (a lone ".") are dropped.
- **Timestamps**: could go backwards near a pause, because Whisper sometimes placed a line after the end of the
  audio it was given.

## [0.3.0] - 2026-10-03

First public release, now also for Windows and macOS.

### Added
- Settings window (gear beside About) with Models, Hugging Face, This computer, Appearance and About tabs. Add
  Whisper models from a Hugging Face list or a folder on this computer; a downloading model shows its progress.
- Windows and macOS builds, for both Apple silicon and Intel Macs, and an AppImage for any Linux distribution.

### Changed
- vScribe is now VScrybe. Notes, settings and downloaded models move to the new name's folders the first
  time it starts.
- Audio is decoded by FFmpeg built into VScrybe, so nothing has to be installed on any system. It is also more
  accurate than the GStreamer pipeline it replaces (stereo was mixed down about 3 dB too quiet).
- Only one model is kept in memory at a time, and uploads are written to disk instead of held in memory.

### Fixed
- On Windows, recording showed a second, browser-style microphone prompt naming the app's local address and
  port. VScrybe's own consent dialog is now the only one.
- Long stretches of speech could be left out when Whisper stopped early in a 30-second window. Transcription now
  resumes where it stopped, retries unreliable output and discards repetition loops.
- Files with a few undecodable packets (some `.amr` recordings) failed entirely; those packets are now skipped.
- Download progress stayed at 0% until a model finished, and a second download waited behind the first.
- Gated Hugging Face models failed with "check your internet connection"; they are now marked and refused.
- Dialogs covered the window controls, and clicking a "Transcription finished" notification didn't open the app.
- Quitting while a note was being transcribed could crash the app. It now stops cleanly, and the note picks up
  again the next time VScrybe starts.

## [0.2.0] - 2026-10-01

Renamed to **VScrybe** and rewritten as a native Rust app. Your sessions and downloaded models move over automatically.

### Changed
- New name: VScrybe, "Convert audio and voice notes to text". The command is now `vscrybe`, and data lives in
  `~/.local/share/vscrybe` (moved from `~/.local/share/vn-transcribe` on first launch).
- The whole app is now one Rust program (Tauri, axum, CTranslate2). No Python, no separate engine process.
- Audio is decoded with the system's GStreamer instead of a bundled FFmpeg.
- The command line is part of the app binary (`vscrybe transcribe`, `vscrybe serve`); `vn ui` is gone.

### Fixed
- Accented English was sometimes detected as another language (often Yoruba), giving garbage text and very slow
  transcription. The language is now a setting, English by default, next to the model picker and on Redo.

### Added
- Language setting with English as the default, plus Auto-detect; on the command line, for example
  `vscrybe transcribe --language yo voice-note.ogg` (any Whisper language code).
- Files you add wait in a tray until you press Send. You can preview or remove them, and they survive a restart.
- Recording works in the desktop app (recorded as WAV), with preview before sending.
- Custom title bar, custom dropdowns, a ⋮ menu for Redo and Remove, and a renaming panel with a character limit.
- A notification when transcription finishes while the app is in the background.
- "Saved to Downloads" toasts with Show in folder, and progress panels for adding files and exporting.

## 0.1.0 - 2026-10-01

First release (Python).

[Unreleased]: https://github.com/Invalid8/vscrybe/compare/v0.4.0...HEAD
[0.4.0]: https://github.com/Invalid8/vscrybe/compare/v0.3.1...v0.4.0
[0.3.1]: https://github.com/Invalid8/vscrybe/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/Invalid8/vscrybe/releases/tag/v0.3.0
[0.2.0]: https://github.com/Invalid8/vscrybe/tree/177b7d3
