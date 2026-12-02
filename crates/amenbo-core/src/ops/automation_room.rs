//! **What a clean-room step is handed, put down in its room** (`AMB-D-1226`): each input that stands
//! ready and each file the step is handed to read, directly inside the room, under a random name of its
//! own ([`crate::tmpdir::random_name`]).
//!
//! **A test run makes no room** ([`Naming::Sample`]): the files are given names made up from their order
//! instead — `file-1.md`, `file-2.png` — so the text the agent would be handed can be shown, and reads
//! the same each time it is shown.
//!
//! **The agent sees two names of a file, and no other** (`AMB-D-1225`): the name the step declared it
//! under, and the random name it was put down as. The file's own name, the working folder's path and
//! anything else that says where it came from stay out of the room. Only the extension is kept, so the
//! agent still knows how to read it — a value is written as text into a `.md`.
//!
//! **Which name stands for which is decided once, when the step is opened** ([`Room`]), and kept on the
//! step execution once the files are down ([`crate::model::AutomationRunStep::placed`]). The text the
//! agent is handed reads the files by it, and a name the agent writes back is turned into the declared
//! one by it.
//!
//! **The room itself is not this module's.** Its path is chosen as the step is opened and kept on the
//! execution ([`crate::model::AutomationRunStep::room`]); the caller makes it
//! ([`crate::tmpdir::make_room`]), and [`Room::place`] is handed the folder and puts the files directly
//! inside it. What came of it is written down by [`super::automation_report::room_placed`]. The room is
//! removed once the step is closed, whichever way it ends: by its way out
//! ([`super::automation_report::done`]), or by its run ending under it
//! ([`super::automation_stop::ended`]).
//!
//! **What the agent wrote is read back out of the room before it is removed**, outside any
//! transaction: the way-out file ([`exit_written`]) and each output's file ([`outs_written`]). What is
//! handed on, attached and put back is [`super::automation_report::room_left`]'s to decide.

use std::collections::BTreeSet;
use std::path::Path;

use crate::blob::BlobStore;
use crate::error::Result;
use crate::model::RunDefFile;
use crate::ops::automation_step::RoomOut;

/// **The files a clean-room step is handed, each with the name it is put down as** — decided when the
/// step is opened ([`Naming`]), and put down by [`Room::place`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Room {
    /// The inputs first, in the order the step declares them, then the files to read, in the order the
    /// step lists them.
    pub files: Vec<RoomFile>,
}

/// One file of a [`Room`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomFile {
    /// The name the step declared it under: the input's port name, or the file to read's name.
    pub name: String,
    /// The name it is put down as — random, or a sample in a test run — its extension kept.
    pub placed_as: String,
    pub from: RoomSource,
}

/// Where one file of a [`Room`] comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoomSource {
    /// An input handed as text — a value, or the address of a link attached in place of a file.
    Text { port_id: i64, text: String },
    /// An input that is a file, by the content address of its bytes.
    Blob { port_id: i64, blob_hash: String },
    /// A file the step is handed to read, read from its working folder when it is put down.
    Read { file_id: i64, path: String, optional: bool },
}

/// One input as [`Room::new`] takes it: the port's name, and what it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoomIn {
    /// Text, put down as a `.md`.
    Text(String),
    /// A file's bytes by their content address, and the file's name — read for its extension alone.
    Blob { blob_hash: String, filename: String },
}

/// **How the files of a clean-room step's room are named.**
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Naming {
    /// At random ([`crate::tmpdir::random_name`]) — a step that is launched, whose room is made.
    Random,
    /// After a sample name the caller makes up, its extension kept — a test run, which makes no room
    /// and shows the names that stand in for the random ones.
    Sample,
}

impl Naming {
    /// **A name for one file**, ending in `ext` and not in `taken`, which it is added to. `sample` is
    /// the name before its extension a test run gives it, and it is the caller's to keep it unlike the
    /// others.
    pub(crate) fn name(self, sample: &str, ext: &str, taken: &mut BTreeSet<String>) -> String {
        match self {
            Naming::Random => loop {
                let name = crate::tmpdir::random_name(ext);
                if taken.insert(name.clone()) {
                    break name;
                }
            },
            Naming::Sample => {
                let name = format!("{sample}{ext}");
                taken.insert(name.clone());
                name
            }
        }
    }
}

impl Room {
    /// **Give each input and each file to read a name of its own**, no two alike — at random, or, for a
    /// test run, `file-<n>` in the order they are listed ([`Naming`]). `ins` is each input that stands
    /// ready, as `(port id, port name, what it holds)`; `reads` the files the step is handed to read.
    pub fn new(ins: Vec<(i64, String, RoomIn)>, reads: &[RunDefFile], naming: Naming) -> Room {
        let mut taken = BTreeSet::new();
        let mut n = 0;
        let mut named = |ext: &str| {
            n += 1;
            naming.name(&format!("file-{n}"), ext, &mut taken)
        };
        let mut files = Vec::with_capacity(ins.len() + reads.len());
        for (port_id, name, held) in ins {
            let (ext, from) = match held {
                RoomIn::Text(text) => (TEXT_EXT.to_string(), RoomSource::Text { port_id, text }),
                RoomIn::Blob { blob_hash, filename } => (ext_of(&filename), RoomSource::Blob { port_id, blob_hash }),
            };
            files.push(RoomFile { name, placed_as: named(&ext), from });
        }
        for read in reads {
            files.push(RoomFile {
                name: read.name.clone(),
                placed_as: named(&ext_of(&read.path)),
                from: RoomSource::Read { file_id: read.id, path: read.path.clone(), optional: read.optional },
            });
        }
        Room { files }
    }

    /// **Put every file down directly inside `dir`**, under its random name. `folder` is the step's
    /// working folder, which a file to read's path is relative to.
    ///
    /// **Every file to read is read before anything is written**, so a required one that is not there
    /// leaves `dir` as it was: nothing is put down, and [`Placing::missing`] names each one that is
    /// not. A file marked optional that is not there is put down empty. A step with no working folder
    /// has none of its files to read there.
    ///
    /// Run outside any transaction: it reads the working folder and writes the room, and the store is
    /// written afterwards from what it answers ([`super::automation_report::room_placed`]).
    pub fn place(&self, dir: &Path, folder: Option<&Path>, blobs: &BlobStore) -> Result<Placing> {
        let mut held: Vec<(&RoomFile, Option<Vec<u8>>)> = Vec::with_capacity(self.files.len());
        let mut missing = Vec::new();
        for file in &self.files {
            let bytes = match &file.from {
                RoomSource::Text { text, .. } => Some(text.clone().into_bytes()),
                RoomSource::Blob { blob_hash, .. } => Some(blobs.read(blob_hash)?),
                RoomSource::Read { path, optional, .. } => match read_from(folder, path) {
                    Ok(bytes) => Some(bytes),
                    Err(_) if *optional => None,
                    Err(why) => {
                        missing.push(Missing { name: file.name.clone(), path: path.clone(), why });
                        continue;
                    }
                },
            };
            held.push((file, bytes));
        }
        if !missing.is_empty() {
            return Ok(Placing { placed: Vec::new(), missing });
        }
        let mut placed = Vec::with_capacity(held.len());
        for (file, bytes) in held {
            std::fs::write(dir.join(&file.placed_as), bytes.as_deref().unwrap_or_default())?;
            let read = match file.from {
                RoomSource::Read { .. } => bytes,
                RoomSource::Text { .. } | RoomSource::Blob { .. } => None,
            };
            placed.push(Placed { file: file.clone(), read });
        }
        Ok(Placing { placed, missing })
    }
}

/// **What [`Room::place`] came to**: the files put down, or, where a required file to read was not
/// there, nothing put down and each file that was not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placing {
    pub placed: Vec<Placed>,
    pub missing: Vec<Missing>,
}

/// One file put down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub file: RoomFile,
    /// What a file to read held, kept on the step execution. `None` for an input — its own record keeps
    /// what it held — and for a file to read that was not there and was put down empty.
    pub read: Option<Vec<u8>>,
}

impl Placed {
    /// Whether it is a file to read that was not there, put down empty.
    pub fn emptied(&self) -> bool {
        matches!(self.file.from, RoomSource::Read { .. }) && self.read.is_none()
    }
}

/// A required file to read that was not there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Missing {
    /// Its name, as the step declared it.
    pub name: String,
    /// Where it was looked for, relative to the step's working folder.
    pub path: String,
    /// Why it could not be read, in the OS's words.
    pub why: String,
}

/// **What the agent wrote in the file it names its way out in**, once it has ended: `None` where it
/// wrote none, and the bytes read as UTF-8, anything else in them replaced, where it did. Which way out
/// that names is [`super::automation_report::exit_named`]'s to say.
pub fn exit_written(room: &Path, file: &str) -> std::io::Result<Option<String>> {
    match std::fs::read(room.join(file)) {
        Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// **What the agent wrote to one output's file**, read out of its room once it has ended — before the
/// room is removed, and outside any transaction. Which of them is handed on, and how, is
/// [`super::automation_report::room_left`]'s to say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutWritten {
    /// The way out and the output the file is for, and its name in the room.
    pub out: RoomOut,
    /// What the file held, or `None` where the agent wrote none.
    pub written: Option<Vec<u8>>,
}

/// **Read each output's file out of the room**, in the order `outs` lists them.
pub fn outs_written(room: &Path, outs: &[RoomOut]) -> std::io::Result<Vec<OutWritten>> {
    outs.iter()
        .map(|out| {
            let written = match std::fs::read(room.join(&out.room)) {
                Ok(bytes) => Some(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e),
            };
            Ok(OutWritten { out: out.clone(), written })
        })
        .collect()
}

/// The extension a value is put down with: it is text, and a `.md` is read as text by every agent.
const TEXT_EXT: &str = ".md";

/// The extension of `name` with its dot, or empty where it has none.
fn ext_of(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default()
}

/// Read one file to read out of `folder`, or say why it cannot be.
fn read_from(folder: Option<&Path>, path: &str) -> std::result::Result<Vec<u8>, String> {
    let Some(folder) = folder else {
        return Err("the step has no working folder".to_string());
    };
    let at = folder.join(path);
    if !at.is_file() {
        return Err("no such file".to_string());
    }
    std::fs::read(&at).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(id: i64, name: &str, path: &str, optional: bool) -> RunDefFile {
        RunDefFile { id, name: name.into(), path: path.into(), optional, room_path: None }
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        amenbo_scratch::scratch(&format!("room-{tag}"))
    }

    /// Each file is given a random name of its own: a value's ends in `.md`, a file's and a file to
    /// read's keep their extension, and nothing of the file's own name is kept.
    #[test]
    fn each_file_is_named_at_random_keeping_its_extension() {
        let room = Room::new(
            vec![
                (1, "計画".into(), RoomIn::Text("書く".into())),
                (2, "図".into(), RoomIn::Blob { blob_hash: "h".into(), filename: "secret-plan.PNG".into() }),
            ],
            &[read(7, "仕様", "docs/spec.json", false), read(8, "メモ", "NOTES", true)],
            Naming::Random,
        );
        let names: Vec<&str> = room.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["計画", "図", "仕様", "メモ"]);
        let exts: Vec<&str> = room.files.iter().map(|f| &f.placed_as[6..]).collect();
        assert_eq!(exts, [".md", ".PNG", ".json", ""]);
        assert!(room.files.iter().all(|f| !f.placed_as.contains("secret") && !f.placed_as.contains("spec")));
        let distinct: BTreeSet<&str> = room.files.iter().map(|f| f.placed_as.as_str()).collect();
        assert_eq!(distinct.len(), 4, "no two alike");
    }

    /// **A test run's names are made up from the order of the files**, each keeping its extension, and
    /// read the same each time.
    #[test]
    fn a_test_run_names_each_file_after_its_order() {
        let made = || {
            Room::new(
                vec![
                    (1, "計画".into(), RoomIn::Text("書く".into())),
                    (2, "図".into(), RoomIn::Blob { blob_hash: "h".into(), filename: "secret-plan.PNG".into() }),
                ],
                &[read(7, "仕様", "docs/spec.json", false), read(8, "メモ", "NOTES", true)],
                Naming::Sample,
            )
        };
        let room = made();
        let names: Vec<&str> = room.files.iter().map(|f| f.placed_as.as_str()).collect();
        assert_eq!(names, ["file-1.md", "file-2.PNG", "file-3.json", "file-4"]);
        assert_eq!(room, made(), "the same each time");
    }

    /// **Everything is put down directly inside the room**: a value as its text, a file as its bytes, a
    /// file to read as it stands in the working folder, and an optional one that is not there empty.
    #[test]
    fn the_files_are_put_down_directly_inside_the_room() {
        let dir = scratch("placed");
        let (room_dir, folder) = (dir.join("room"), dir.join("work"));
        std::fs::create_dir_all(&room_dir).unwrap();
        std::fs::create_dir_all(folder.join("docs")).unwrap();
        std::fs::write(folder.join("docs/spec.md"), "仕様です").unwrap();
        let blobs = BlobStore::at(dir.join("blobs"));
        let blob = blobs.ingest_bytes(b"\x89PNG").unwrap();
        let room = Room::new(
            vec![
                (1, "計画".into(), RoomIn::Text("書く".into())),
                (2, "図".into(), RoomIn::Blob { blob_hash: blob.hash.clone(), filename: "a.png".into() }),
            ],
            &[read(7, "仕様", "docs/spec.md", false), read(8, "メモ", "notes.md", true)],
            Naming::Random,
        );

        let placing = room.place(&room_dir, Some(folder.as_path()), &blobs).unwrap();

        assert!(placing.missing.is_empty());
        let at = |n: usize| std::fs::read(room_dir.join(&room.files[n].placed_as)).unwrap();
        assert_eq!(at(0), "書く".as_bytes());
        assert_eq!(at(1), b"\x89PNG");
        assert_eq!(at(2), "仕様です".as_bytes());
        assert_eq!(at(3), b"", "an optional file that is not there is put down empty");
        let mut listed: Vec<String> = std::fs::read_dir(&room_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        listed.sort();
        let mut named: Vec<String> = room.files.iter().map(|f| f.placed_as.clone()).collect();
        named.sort();
        assert_eq!(listed, named, "nothing else, and nothing in a folder");
        let reads: Vec<(Option<&[u8]>, bool)> =
            placing.placed.iter().map(|p| (p.read.as_deref(), p.emptied())).collect();
        assert_eq!(
            reads,
            [(None, false), (None, false), (Some("仕様です".as_bytes()), false), (None, true)],
            "what a file to read held is kept, and an input's is not"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A required file to read that is not there puts nothing down**, and says which it was.
    #[test]
    fn a_required_file_not_there_puts_nothing_down() {
        let dir = scratch("missing");
        let (room_dir, folder) = (dir.join("room"), dir.join("work"));
        std::fs::create_dir_all(&room_dir).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        let blobs = BlobStore::at(dir.join("blobs"));
        let room = Room::new(
            vec![(1, "計画".into(), RoomIn::Text("書く".into()))],
            &[read(7, "仕様", "docs/spec.md", false), read(8, "メモ", "notes.md", true)],
            Naming::Random,
        );

        let placing = room.place(&room_dir, Some(folder.as_path()), &blobs).unwrap();

        assert!(placing.placed.is_empty());
        let missing: Vec<(&str, &str)> = placing.missing.iter().map(|m| (m.name.as_str(), m.path.as_str())).collect();
        assert_eq!(missing, [("仕様", "docs/spec.md")], "the optional one is not missed");
        assert_eq!(std::fs::read_dir(&room_dir).unwrap().count(), 0, "the room is left as it was");

        let nowhere = room.place(&room_dir, None, &blobs).unwrap();
        assert_eq!(nowhere.missing.len(), 1, "a step with no working folder has no file to read");
        std::fs::remove_dir_all(&dir).ok();
    }
}
