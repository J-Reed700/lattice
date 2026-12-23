//! A file in a folder the user asked Lattice to watch, and when it is due to
//! be imported.

/// A file's size and modification time: a change to either means its content
/// may have changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub size_bytes: u64,
    /// Milliseconds since the Unix epoch; negative before it.
    pub modified_ms: i64,
}

/// A watched file as it was when Lattice last read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadFile {
    pub stamp: FileStamp,
    /// The document it became, or `None` when it held nothing to index.
    pub document_id: Option<String>,
}

impl ReadFile {
    /// Whether a file stamped `now` should be imported, given what is on
    /// record about it.
    ///
    /// One that became a document is never due again, even if that document
    /// is gone: the user removed it. One that could not be indexed is due
    /// once it has changed.
    pub fn is_due(on_record: Option<&Self>, now: FileStamp) -> bool {
        match on_record {
            None => true,
            Some(read) => read.document_id.is_none() && read.stamp != now,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEFORE: FileStamp = FileStamp {
        size_bytes: 10,
        modified_ms: 1_000,
    };
    const AFTER: FileStamp = FileStamp {
        size_bytes: 10,
        modified_ms: 2_000,
    };

    fn read(document_id: Option<&str>) -> ReadFile {
        ReadFile {
            stamp: BEFORE,
            document_id: document_id.map(str::to_owned),
        }
    }

    #[test]
    fn a_file_is_due_until_it_has_been_read() {
        assert!(ReadFile::is_due(None, BEFORE));
        assert!(!ReadFile::is_due(Some(&read(Some("doc"))), BEFORE));
        assert!(!ReadFile::is_due(Some(&read(None)), BEFORE));
    }

    #[test]
    fn only_a_file_that_could_not_be_indexed_is_due_again_when_it_changes() {
        assert!(ReadFile::is_due(Some(&read(None)), AFTER));
        assert!(!ReadFile::is_due(Some(&read(Some("doc"))), AFTER));
    }
}
