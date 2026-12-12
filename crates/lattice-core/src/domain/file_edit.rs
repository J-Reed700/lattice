//! The rules of saving a file the person edited.
//!
//! Lattice may edit and save a file: one that exists, is plain UTF-8 text and
//! was read whole. It never creates, renames or deletes a file, and never
//! touches a repository's own data. A save names the version the editor
//! started from by its fingerprint; if the file on disk has moved on, nothing
//! is written and the person decides what to keep.
//!
//! The editor hands back text with `\n` line breaks and without the byte-order
//! mark, because that is all it can show. What it cannot see (CRLF, a BOM) is
//! the disk file's own detail, and the rules here put it back so a save
//! changes only what the person changed.
//!
//! Pure: this module imports nothing but `std`. It does no I/O and does not
//! hash: the adapter reads the file and computes the SHA-256, and the domain
//! checks the fingerprint it is given.

use std::fmt;

/// The most bytes a file may have to be opened as text, and so to be edited
/// and saved: its byte-order mark and its line endings count. Explorer shows
/// no text past it, and a save never writes a file past it, because Lattice
/// could not open that file again to save it a second time.
pub const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;

/// The UTF-8 byte-order mark: some editors on Windows put it first in a file.
const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// Why a rule refused, written for the person who will read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileEditError {
    /// Not the 64 lowercase hex characters of a SHA-256.
    NotAFingerprint,
    /// The file is not text Lattice can write back without damaging it.
    NotText(NotText),
    /// The edited text holds a NUL character.
    TextHasNul,
    /// The file as it would be saved, with its line endings and byte-order
    /// mark, is over [`MAX_TEXT_BYTES`].
    TextTooLarge { bytes: usize },
    /// The path is inside a `.git` folder, which holds the repository's own
    /// data and its hooks.
    InsideGitFolder,
}

/// What stops a file from being text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotText {
    /// It holds a NUL byte, as a binary file does.
    HasNul,
    /// It is not valid UTF-8, so reading it as text would replace bytes.
    NotUtf8,
}

impl fmt::Display for FileEditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAFingerprint => {
                f.write_str("That isn't a file fingerprint. Reopen the file and try again.")
            }
            Self::NotText(NotText::HasNul) => f.write_str(
                "This file has NUL bytes in it, so it isn't text Lattice can edit.",
            ),
            Self::NotText(NotText::NotUtf8) => f.write_str(
                "This file isn't UTF-8 text, and saving it would change its bytes, so Lattice won't edit it.",
            ),
            Self::TextHasNul => f.write_str(
                "The text contains a NUL character, which Lattice doesn't write into a file.",
            ),
            Self::TextTooLarge { bytes } => write!(
                f,
                "The file would be {} MiB once saved; Lattice saves files of up to {} MiB.",
                bytes.div_ceil(1024 * 1024),
                MAX_TEXT_BYTES / (1024 * 1024),
            ),
            Self::InsideGitFolder => {
                f.write_str("Lattice doesn't edit files inside a .git folder.")
            }
        }
    }
}

impl std::error::Error for FileEditError {}

/// The SHA-256 of a file's bytes, as 64 lowercase hex characters: the name of
/// one version of the file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Fingerprint(String);

impl Fingerprint {
    /// Checks a fingerprint that came from outside (the editor sends back the
    /// one it was given).
    pub fn parse(value: &str) -> Result<Self, FileEditError> {
        let hex = value.len() == 64
            && value
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        if hex {
            Ok(Self(value.to_owned()))
        } else {
            Err(FileEditError::NotAFingerprint)
        }
    }

    /// Spells a SHA-256 digest the adapter computed.
    pub fn from_digest(digest: [u8; 32]) -> Self {
        Self(digest.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How a file ends its lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
}

impl LineEnding {
    /// The file's own ending, taken from its first line break: `\r\n` is CRLF,
    /// anything else (a lone `\n` or `\r`, or no break at all) is LF. A file
    /// that mixes endings is saved with the first one, so a save may even them
    /// out; that is the one thing a save changes that the person did not.
    pub fn detect(text: &str) -> Self {
        let bytes = text.as_bytes();
        for (index, byte) in bytes.iter().enumerate() {
            match byte {
                b'\n' => return Self::Lf,
                b'\r' => {
                    return if bytes.get(index + 1) == Some(&b'\n') {
                        Self::CrLf
                    } else {
                        Self::Lf
                    }
                }
                _ => {}
            }
        }
        Self::Lf
    }

    /// The editor's text, which breaks lines with `\n`, written with this
    /// ending. A break that already is `\r\n` is one break whichever ending
    /// is asked for: CRLF never doubles it, and LF takes it down to `\n`, so
    /// a file does not end up with both.
    pub fn apply(self, text_with_lf: &str) -> String {
        match self {
            Self::Lf => text_with_lf.replace("\r\n", "\n"),
            Self::CrLf => {
                let mut out = String::with_capacity(text_with_lf.len() + text_with_lf.len() / 32);
                let mut after_cr = false;
                for character in text_with_lf.chars() {
                    if character == '\n' && !after_cr {
                        out.push('\r');
                    }
                    out.push(character);
                    after_cr = character == '\r';
                }
                out
            }
        }
    }
}

/// Splits a leading UTF-8 byte-order mark off a file's bytes.
pub fn split_bom(bytes: &[u8]) -> (bool, &[u8]) {
    match bytes.strip_prefix(BOM.as_slice()) {
        Some(rest) => (true, rest),
        None => (false, bytes),
    }
}

/// A file read as text, with what the editor cannot show: the line ending and
/// whether a byte-order mark came first. The text is without the mark and
/// still has the file's own line endings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskText {
    text: String,
    line_ending: LineEnding,
    bom: bool,
}

impl DiskText {
    /// Reads a file's bytes as text, or says why it is not text to edit.
    pub fn read(bytes: &[u8]) -> Result<Self, FileEditError> {
        let (bom, body) = split_bom(bytes);
        if body.contains(&0) {
            return Err(FileEditError::NotText(NotText::HasNul));
        }
        let text = std::str::from_utf8(body)
            .map_err(|_| FileEditError::NotText(NotText::NotUtf8))?
            .to_owned();
        Ok(Self {
            line_ending: LineEnding::detect(&text),
            text,
            bom,
        })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn into_text(self) -> String {
        self.text
    }

    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    pub fn has_bom(&self) -> bool {
        self.bom
    }
}

/// The text the editor handed back, ready to be written: free of NUL and,
/// with the disk file's line endings and byte-order mark put back, within
/// [`MAX_TEXT_BYTES`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditedText {
    text: String,
    bom: bool,
}

impl EditedText {
    /// Puts the disk file's `line_ending` back on the editor's text and
    /// checks the limit on what will be written, not on what the editor held:
    /// CRLF is a byte more per line, and the byte-order mark (`bom`, when the
    /// disk file had one) is three.
    pub fn new(
        text_with_lf: &str,
        line_ending: LineEnding,
        bom: bool,
    ) -> Result<Self, FileEditError> {
        if text_with_lf.contains('\0') {
            return Err(FileEditError::TextHasNul);
        }
        let text = line_ending.apply(text_with_lf);
        let bytes = text.len() + usize::from(bom) * BOM.len();
        if bytes > MAX_TEXT_BYTES {
            return Err(FileEditError::TextTooLarge { bytes });
        }
        Ok(Self { text, bom })
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The bytes of the file: the byte-order mark first when the disk file
    /// had one.
    pub fn into_bytes(self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.text.len() + usize::from(self.bom) * BOM.len());
        if self.bom {
            bytes.extend_from_slice(&BOM);
        }
        bytes.extend_from_slice(self.text.as_bytes());
        bytes
    }
}

/// What a save does, given the version the editor started from and the one on
/// disk now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveDecision {
    /// The file is as the editor found it: write it.
    Write,
    /// The file changed on disk since: write nothing, and let the person see
    /// the disk's version and choose.
    Conflict,
}

pub fn decide(expected: &Fingerprint, on_disk: &Fingerprint) -> SaveDecision {
    if expected == on_disk {
        SaveDecision::Write
    } else {
        SaveDecision::Conflict
    }
}

/// Refuses a path inside a `.git` folder (or a `.git` file, as a worktree or
/// submodule has). Its files are the repository's own: a change there is not
/// editing a file but changing what git does, and Lattice never does that.
/// The path is `/`- or `\`-separated. It may be relative to the folder, or a
/// whole location: a folder opened from inside `.git` holds only paths that
/// look harmless relative to it, so the place it really is must be checked
/// too.
pub fn check_path(path: &str) -> Result<(), FileEditError> {
    let inside = path
        .split(['/', '\\'])
        .any(|part| part.eq_ignore_ascii_case(".git"));
    if inside {
        Err(FileEditError::InsideGitFolder)
    } else {
        Ok(())
    }
}

#[cfg(test)]
#[path = "file_edit_tests.rs"]
mod tests;
