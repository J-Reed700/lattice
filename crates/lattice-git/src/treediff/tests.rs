use super::*;
use lattice_core::domain::git_review::FileMode;
use std::collections::HashMap;

/// An in-memory object store of folders that counts how many it was asked for.
#[derive(Default)]
struct Store {
    trees: HashMap<ObjectId, Vec<TreeEntry>>,
    next: u64,
    opened: usize,
}

impl Trees for Store {
    fn entries(&mut self, tree: &ObjectId) -> Result<Vec<TreeEntry>> {
        self.opened += 1;
        Ok(self.trees.get(tree).cloned().unwrap_or_default())
    }
}

impl Store {
    /// A fresh id, standing for a file version or a folder.
    fn id(&mut self) -> ObjectId {
        self.next += 1;
        ObjectId::from_hex(format!("{:040x}", self.next).as_bytes()).unwrap()
    }

    fn file(&mut self, name: &str) -> TreeEntry {
        TreeEntry {
            name: name.as_bytes().to_vec(),
            kind: EntryKind::Blob,
            id: self.id(),
        }
    }

    /// A folder holding `entries`; returns its id.
    fn folder(&mut self, entries: Vec<TreeEntry>) -> ObjectId {
        let id = self.id();
        self.trees.insert(id, entries);
        id
    }
}

fn named(entry: &TreeEntry, id: ObjectId) -> TreeEntry {
    TreeEntry {
        id,
        ..entry.clone()
    }
}

fn folder_entry(name: &str, id: ObjectId) -> TreeEntry {
    TreeEntry {
        name: name.as_bytes().to_vec(),
        kind: EntryKind::Tree,
        id,
    }
}

fn paths(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.path.as_str()).collect()
}

#[test]
fn one_changed_file_in_fifty_thousand_opens_only_the_folders_on_its_way() {
    let mut store = Store::default();
    // 100 folders of 10 sub-folders of 50 files: 50,000 files.
    let mut left = Vec::new();
    let mut right = Vec::new();
    for top in 0..100 {
        let mut subs_left = Vec::new();
        let mut subs_right = Vec::new();
        for sub in 0..10 {
            let files: Vec<TreeEntry> = (0..50).map(|n| store.file(&format!("f{n}"))).collect();
            let id = store.folder(files.clone());
            subs_left.push(folder_entry(&format!("s{sub}"), id));
            if (top, sub) == (42, 7) {
                // The same folder with one file changed.
                let mut changed = files;
                changed[5] = named(&changed[5], store.id());
                let id = store.folder(changed);
                subs_right.push(folder_entry(&format!("s{sub}"), id));
            } else {
                subs_right.push(folder_entry(&format!("s{sub}"), id));
            }
        }
        let a = store.folder(subs_left);
        let b = if top == 42 {
            store.folder(subs_right)
        } else {
            a
        };
        left.push(folder_entry(&format!("d{top}"), a));
        right.push(folder_entry(&format!("d{top}"), b));
    }
    let old = store.folder(left);
    let new = store.folder(right);

    store.opened = 0;
    let sorted = between(&mut store, b"", Some(old), Some(new)).unwrap();

    assert!(sorted.added.is_empty() && sorted.deleted.is_empty());
    assert_eq!(sorted.changed.len(), 1);
    assert_eq!(sorted.changed[0].1.path.as_str(), "d42/s7/f5");
    // Root, d42, s7: each on both sides. Nothing near 50,000.
    assert_eq!(store.opened, 6, "only the folders on the way were opened");
}

#[test]
fn equal_trees_open_nothing() {
    let mut store = Store::default();
    let file = store.file("a");
    let root = store.folder(vec![file]);
    let sorted = between(&mut store, b"", Some(root), Some(root)).unwrap();
    assert!(sorted.added.is_empty() && sorted.deleted.is_empty() && sorted.changed.is_empty());
    assert_eq!(store.opened, 0);
}

#[test]
fn added_deleted_and_changed_files_are_told_apart_and_in_path_order() {
    let mut store = Store::default();
    let (kept, gone, edited) = (
        store.file("kept"),
        store.file("b-gone"),
        store.file("c-edit"),
    );
    let x = store.file("x");
    let inner_old = store.folder(vec![x]);
    let old = store.folder(vec![
        kept.clone(),
        gone,
        edited.clone(),
        folder_entry("dir", inner_old),
    ]);
    let (fresh, again) = (store.file("a-new"), store.file("dir-new"));
    let (edited_id, y) = (store.id(), store.file("y"));
    let inner_new = store.folder(vec![y.clone(), again.clone()]);
    let new = store.folder(vec![
        fresh,
        kept,
        named(&edited, edited_id),
        folder_entry("dir", inner_new),
    ]);

    let sorted = between(&mut store, b"", Some(old), Some(new)).unwrap();

    assert_eq!(paths(&sorted.added), ["a-new", "dir/dir-new", "dir/y"]);
    assert_eq!(paths(&sorted.deleted), ["b-gone", "dir/x"]);
    assert_eq!(sorted.changed.len(), 1);
    assert_eq!(sorted.changed[0].0.path.as_str(), "c-edit");
    assert_eq!(sorted.changed[0].0.id, edited.id);
    assert_eq!(sorted.changed[0].1.id, edited_id);
}

#[test]
fn a_file_that_became_a_folder_and_the_reverse_are_a_deletion_and_additions() {
    let mut store = Store::default();
    let (was_file, inner) = (store.file("thing"), store.file("inside"));
    let was_folder_id = store.folder(vec![inner]);
    let old = store.folder(vec![was_file, folder_entry("other", was_folder_id)]);
    let (now_inner, now_file) = (store.file("inside"), store.file("other"));
    let now_folder_id = store.folder(vec![now_inner]);
    let new = store.folder(vec![folder_entry("thing", now_folder_id), now_file]);

    let sorted = between(&mut store, b"", Some(old), Some(new)).unwrap();

    assert_eq!(paths(&sorted.deleted), ["other/inside", "thing"]);
    assert_eq!(paths(&sorted.added), ["other", "thing/inside"]);
    assert!(sorted.changed.is_empty());
}

#[test]
fn a_chmod_is_a_change_and_a_prefix_puts_the_folder_in_front_of_every_path() {
    let mut store = Store::default();
    let plain = store.file("run.sh");
    let executable = TreeEntry {
        kind: EntryKind::BlobExecutable,
        ..plain.clone()
    };
    let old = store.folder(vec![plain]);
    let new = store.folder(vec![executable]);

    let sorted = between(&mut store, b"tools", Some(old), Some(new)).unwrap();

    assert_eq!(sorted.changed.len(), 1);
    assert_eq!(sorted.changed[0].1.path.as_str(), "tools/run.sh");
    assert_eq!(sorted.changed[0].0.mode, FileMode::Regular);
    assert_eq!(sorted.changed[0].1.mode, FileMode::Executable);
}

#[test]
fn every_file_of_a_tree_comes_back_in_path_order_and_a_missing_side_is_empty() {
    let mut store = Store::default();
    let (z, a) = (store.file("z"), store.file("a"));
    let leaf = store.file("deep.txt");
    let deep = store.folder(vec![leaf]);
    let root = store.folder(vec![z, folder_entry("m", deep), a]);

    let all = files(&mut store, b"", root).unwrap();
    assert_eq!(paths(&all), ["a", "m/deep.txt", "z"]);

    let nothing = between(&mut store, b"", None, None).unwrap();
    assert!(nothing.added.is_empty() && nothing.deleted.is_empty());
}

#[test]
fn a_name_that_is_not_text_is_left_out_not_fatal() {
    let mut store = Store::default();
    let bad = TreeEntry {
        name: vec![0xff, 0xfe],
        kind: EntryKind::Blob,
        id: store.id(),
    };
    let good = store.file("good");
    let root = store.folder(vec![bad, good]);
    let all = files(&mut store, b"", root).unwrap();
    assert_eq!(paths(&all), ["good"]);
}

#[test]
fn a_very_deep_tree_does_not_overflow_the_stack() {
    let mut store = Store::default();
    let mut inner = {
        let file = store.file("leaf");
        store.folder(vec![file])
    };
    for _ in 0..20_000 {
        inner = store.folder(vec![folder_entry("d", inner)]);
    }
    let all = files(&mut store, b"", inner).unwrap();
    assert_eq!(all.len(), 1);
}
