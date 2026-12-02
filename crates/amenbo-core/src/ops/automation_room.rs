//! **What a clean-room step is handed, put down in its room** (`AMB-D-1226`): each input that stands
//! ready and each file the step is handed to read, at the path inside the room whoever built the step
//! decided for it ([`crate::model::RunDefPort::room_path`], [`crate::model::RunDefFile::room_path`],
//! `AMB-D-1240`). A path may hold folders (`src/score.abc`); they are made as the file is put down.
//!
//! **A test run makes no room** ([`Naming::Sample`]): the files are given names made up from their order
//! instead — `file-1.md`, `file-2.png` — so the text the agent would be handed can be shown, and reads
//! the same each time it is shown.
//!
//! **The agent sees two names of a file, and no other** (`AMB-D-1225`): the name the step declared it
//! under, and the path it was put down at. The file's own name, the working folder's path and anything
//! else that says where it came from stay out of the room.
//!
//! **The files the step does not decide a path for are named by Amenbo** ([`free_name`]): the one the
//! agent names its way out in, and each value output's. Each takes a fixed name, numbered on where it
//! would overlap a path the step decided.
//!
//! **Which name stands for which is decided once, when the step is opened** ([`Room`]), and kept on the
//! step execution once the files are down ([`crate::model::AutomationRunStep::placed`]). The text the
//! agent is handed reads the files by it. Of the names the agent writes back, only the ones Amenbo
//! gave are turned into the declared ones ([`super::automation_report::room_left`]); a path the step
//! decided is kept as it is.
//!
//! **The room itself is not this module's.** Its path is chosen as the step is opened and kept on the
//! execution ([`crate::model::AutomationRunStep::room`]); the caller makes it
//! ([`crate::tmpdir::make_room`]), and [`Room::place`] is handed the folder and puts the files inside
//! it. What came of it is written down by [`super::automation_report::room_placed`]. The room is
//! removed once the step is closed, whichever way it ends: by its way out
//! ([`super::automation_report::done`]), or by its run ending under it
//! ([`super::automation_stop::ended`]).
//!
//! **What the agent wrote is read back out of the room before it is removed**, outside any
//! transaction: the way-out file ([`exit_written`]), and where each output's file is and how large
//! ([`outs_written`]). Each output's file is put in the blob store as a file, held to the per-file
//! limit of an attachment ([`outs_kept`]), never read whole into memory. Only a value is read whole,
//! as text, once it is handed on ([`value_written`]). What is handed on, attached and put back is
//! [`super::automation_report::room_left`]'s to decide.
//!
//! **Files go in and out of the room as files**: an input that is a file is copied from the blob store,
//! and a file to read from the working folder, without being read whole into memory.

use std::fs::File;
use std::path::{Path, PathBuf};

use crate::blob::{BlobRef, BlobStore, CapacityPolicy};
use crate::error::{Error, Result};
use crate::model::RunDefFile;
use crate::ops::automation::room_paths_overlap;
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
    /// The path inside the room it is put down at, as the step decided it — or a sample in a test run.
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

/// One input as [`Room::new`] takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomInput {
    /// The port's id ([`crate::model::RunDefPort::id`]).
    pub port_id: i64,
    /// The port's name.
    pub name: String,
    /// Where the step decided the input goes inside the room ([`crate::model::RunDefPort::room_path`]).
    pub room_path: Option<String>,
    pub held: RoomIn,
}

/// What one input holds, as [`Room::new`] takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoomIn {
    /// Text — a test run's sample name for it is a `.md`.
    Text(String),
    /// A file's bytes by their content address, and the file's name — read for a test run's sample
    /// name's extension alone.
    Blob { blob_hash: String, filename: String },
}

/// **How the files of a clean-room step's room are named.**
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Naming {
    /// At the paths the step decided (`AMB-D-1240`) — a step that is launched, whose room is made. A
    /// file the step decided no path for is refused ([`Naming::decided`]).
    Decided,
    /// After a sample name made up from the file's order, its extension kept — a test run, which makes
    /// no room and shows the names that stand in for the paths.
    Sample,
}

impl Naming {
    /// **The path inside the room one file the step decides a path for is put at**: `decided` where the
    /// room is made, and `sample` before `ext` in a test run. `step` and `said` name the step and the
    /// file in the refusal of one with no path.
    ///
    /// Every row and every saved version was given a path by v163, and a save refuses a file with none,
    /// so a launch that meets one stops rather than make a name up.
    pub(crate) fn decided(
        self,
        decided: Option<&str>,
        sample: &str,
        ext: &str,
        step: &str,
        said: &str,
    ) -> Result<String> {
        match self {
            Naming::Decided => decided.map(str::to_string).ok_or_else(|| {
                Error::invalid(format!(
                    "step '{step}' is run in a clean room, and does not say where {said} goes inside the room \
                     — give it a path inside the clean room and save the automation again"
                ))
            }),
            Naming::Sample => Ok(format!("{sample}{ext}")),
        }
    }
}

/// **A name of Amenbo's own for a file the step decides no path for** — the file the agent names its way
/// out in, or a value output's: `stem` then `ext`, and where that overlaps a name in `taken`
/// ([`room_paths_overlap`]: the same file, one making a folder of the other, or the same but for case),
/// `stem-2`, `stem-3` and on until it does not. The name is added to `taken`.
pub(crate) fn free_name(stem: &str, ext: &str, taken: &mut Vec<String>) -> String {
    let mut name = format!("{stem}{ext}");
    let mut n = 1;
    while taken.iter().any(|one| room_paths_overlap(one, &name)) {
        n += 1;
        name = format!("{stem}-{n}{ext}");
    }
    taken.push(name.clone());
    name
}

impl Room {
    /// **Give each input and each file to read the path the step decided for it** — or, for a test run,
    /// `file-<n>` in the order they are listed ([`Naming`]). `ins` is each input that stands ready;
    /// `reads` the files the step is handed to read. `step` is the step's name, for the refusal of a
    /// file with no path.
    pub fn new(ins: Vec<RoomInput>, reads: &[RunDefFile], naming: Naming, step: &str) -> Result<Room> {
        let mut n = 0;
        let mut sample = || {
            n += 1;
            format!("file-{n}")
        };
        let mut files = Vec::with_capacity(ins.len() + reads.len());
        for one in ins {
            let (ext, from) = match one.held {
                RoomIn::Text(text) => (TEXT_EXT.to_string(), RoomSource::Text { port_id: one.port_id, text }),
                RoomIn::Blob { blob_hash, filename } => {
                    (ext_of(&filename), RoomSource::Blob { port_id: one.port_id, blob_hash })
                }
            };
            let said = format!("the input '{}'", one.name);
            let placed_as = naming.decided(one.room_path.as_deref(), &sample(), &ext, step, &said)?;
            files.push(RoomFile { name: one.name, placed_as, from });
        }
        for read in reads {
            let said = format!("the file '{}'", read.name);
            let placed_as = naming.decided(read.room_path.as_deref(), &sample(), &ext_of(&read.path), step, &said)?;
            files.push(RoomFile {
                name: read.name.clone(),
                placed_as,
                from: RoomSource::Read { file_id: read.id, path: read.path.clone(), optional: read.optional },
            });
        }
        Ok(Room { files })
    }

    /// **Put every file down inside `dir`**, at its path in the room. `folder` is the step's working
    /// folder, which a file to read's path is relative to.
    ///
    /// **Every file is opened before anything is written**, so a required file to read that is not
    /// there leaves `dir` as it was: nothing is put down, and [`Placing::missing`] names each one that
    /// is not. A file marked optional that is not there is put down empty. A step with no working folder
    /// has none of its files to read there.
    ///
    /// **A file is copied, not read whole into memory**: an input that is a file from its bytes in the
    /// blob store, and a file to read from the working folder. The folders on the way to a name are
    /// made.
    ///
    /// Run outside any transaction: it reads the working folder and writes the room, and the store is
    /// written afterwards from what it answers ([`super::automation_report::room_placed`]).
    pub fn place(&self, dir: &Path, folder: Option<&Path>, blobs: &BlobStore) -> Result<Placing> {
        let mut held: Vec<(&RoomFile, Held<'_>)> = Vec::with_capacity(self.files.len());
        let mut missing = Vec::new();
        for file in &self.files {
            let from = match &file.from {
                RoomSource::Text { text, .. } => Held::Text(text),
                RoomSource::Blob { blob_hash, .. } => Held::Blob(blobs.open(blob_hash)?),
                RoomSource::Read { path, optional, .. } => match open_from(folder, path) {
                    Ok(opened) => Held::Read(opened),
                    Err(_) if *optional => Held::Emptied,
                    Err(why) => {
                        missing.push(Missing { name: file.name.clone(), path: path.clone(), why });
                        continue;
                    }
                },
            };
            held.push((file, from));
        }
        if !missing.is_empty() {
            return Ok(Placing { placed: Vec::new(), missing });
        }
        let mut placed = Vec::with_capacity(held.len());
        for (file, from) in held {
            let to = dir.join(&file.placed_as);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&to)?;
            let read = match from {
                Held::Text(text) => {
                    std::io::Write::write_all(&mut out, text.as_bytes())?;
                    None
                }
                Held::Blob(mut opened) => {
                    std::io::copy(&mut opened, &mut out)?;
                    None
                }
                Held::Read(mut opened) => {
                    std::io::copy(&mut opened, &mut out)?;
                    Some(to)
                }
                Held::Emptied => None,
            };
            placed.push(Placed { file: file.clone(), read });
        }
        Ok(Placing { placed, missing })
    }
}

/// What one file of a [`Room`] is put down from, opened before anything is written.
enum Held<'a> {
    Text(&'a str),
    Blob(File),
    Read(File),
    /// A file to read marked optional that is not there.
    Emptied,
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
    /// Where a file to read was put down in the room, to be kept on the step execution from there.
    /// `None` for an input — its own record keeps what it held — and for a file to read that was not
    /// there and was put down empty.
    pub read: Option<PathBuf>,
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

/// **The file the agent wrote one output to**, looked up in its room once it has ended — before the
/// room is removed, and outside any transaction. Which of them is handed on, and how, is
/// [`super::automation_report::room_left`]'s to say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutWritten {
    /// The way out and the output the file is for, and its name in the room.
    pub out: RoomOut,
    /// Where the file is and how large, or `None` where the agent wrote none.
    pub written: Option<Written>,
}

/// One output's file the agent wrote in its room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    pub path: PathBuf,
    /// Its size in bytes, as it stood when it was looked up.
    pub size: u64,
}

/// **Look up each output's file in the room**, in the order `outs` lists them — where it is and how
/// large, nothing of it read. A name that is there but is not a regular file is an error, as a file that
/// cannot be read is.
pub fn outs_written(room: &Path, outs: &[RoomOut]) -> std::io::Result<Vec<OutWritten>> {
    outs.iter()
        .map(|out| {
            let path = room.join(&out.room);
            let written = match std::fs::metadata(&path) {
                Ok(meta) if meta.is_file() => Some(Written { path, size: meta.len() }),
                Ok(_) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("{} is not a regular file", out.room),
                    ));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(e),
            };
            Ok(OutWritten { out: out.clone(), written })
        })
        .collect()
}

/// **What became of one output's file in the blob store**: its content address, or why it was not
/// kept — the sentence the error way out says it with.
pub type Kept = std::result::Result<BlobRef, String>;

/// **Put each output's file the agent wrote in the blob store**, in the order `outs` lists them — each
/// copied as a file ([`BlobStore::ingest_path`]), never read whole into memory, once its size is held
/// to the per-file limit of an attachment of its kind (`limits`, by the extension of its name in the
/// room). One over the limit is not put in the store: it is [`Kept`]'s `Err`, and an output of the way
/// out taken that holds it leaves by the error way out
/// ([`super::automation_report::room_left`]). `None` where the agent wrote none.
///
/// Run outside any transaction, as an attachment's bytes always are put in the store. A value's file is
/// put in the store too: no file output takes it, so it stays unreferenced, and the sweep collects it.
pub fn outs_kept(outs: &[OutWritten], limits: &CapacityPolicy, blobs: &BlobStore) -> Result<Vec<Option<Kept>>> {
    outs.iter()
        .map(|one| {
            let Some(written) = &one.written else { return Ok(None) };
            let mime = crate::blob::mime_from_filename(&one.out.room);
            if let Err(over) = limits.check_per_file(mime, written.size) {
                return Ok(Some(Err(over.to_string())));
            }
            Ok(Some(Ok(blobs.ingest_path(&written.path)?)))
        })
        .collect()
}

/// **The most a value output's file may hold**: 1 MiB. A value is read whole as text, kept on the
/// execution and handed on as text — to a prompt among others — so one larger than this is refused
/// rather than read into memory, and the step leaves by the error way out. Something that large is a
/// file output's to carry.
pub const VALUE_MAX: u64 = 1024 * 1024;

/// **What the agent wrote to a value output's file**, read whole as UTF-8, anything else in it replaced,
/// and the spaces and line breaks around it dropped — or why it is not taken: over [`VALUE_MAX`], or not
/// readable.
pub fn value_written(written: &Written) -> std::result::Result<String, String> {
    if written.size > VALUE_MAX {
        return Err(format!("is {} bytes, over the {VALUE_MAX} bytes a value may hold", written.size));
    }
    let bytes = std::fs::read(&written.path).map_err(|e| format!("could not be read: {e}"))?;
    Ok(String::from_utf8_lossy(&bytes).trim().to_string())
}

/// The extension a test run's sample name for a value ends in: it is text, and a `.md` is read as text
/// by every agent.
const TEXT_EXT: &str = ".md";

/// The extension of `name` with its dot, or empty where it has none.
fn ext_of(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|ext| format!(".{}", ext.to_string_lossy()))
        .unwrap_or_default()
}

/// Open one file to read in `folder`, or say why it cannot be.
fn open_from(folder: Option<&Path>, path: &str) -> std::result::Result<File, String> {
    let Some(folder) = folder else {
        return Err("the step has no working folder".to_string());
    };
    let at = folder.join(path);
    if !at.is_file() {
        return Err("no such file".to_string());
    }
    File::open(&at).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(id: i64, name: &str, path: &str, optional: bool, room_path: &str) -> RunDefFile {
        RunDefFile { id, name: name.into(), path: path.into(), optional, room_path: Some(room_path.into()) }
    }

    fn input(port_id: i64, name: &str, room_path: &str, held: RoomIn) -> RoomInput {
        RoomInput { port_id, name: name.into(), room_path: Some(room_path.into()), held }
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        amenbo_scratch::scratch(&format!("room-{tag}"))
    }

    /// **Each file is put at the path the step decided**, folders and all, and nothing of the file's own
    /// name or where it was read from is kept.
    #[test]
    fn each_file_is_named_by_the_path_the_step_decided() {
        let room = Room::new(
            vec![
                input(1, "計画", "plan.md", RoomIn::Text("書く".into())),
                input(2, "図", "img/figure.png", RoomIn::Blob { blob_hash: "h".into(), filename: "secret-plan.PNG".into() }),
            ],
            &[read(7, "仕様", "docs/spec.json", false, "src/score.abc"), read(8, "メモ", "NOTES", true, "notes")],
            Naming::Decided,
            "直す",
        )
        .unwrap();
        let names: Vec<(&str, &str)> = room.files.iter().map(|f| (f.name.as_str(), f.placed_as.as_str())).collect();
        assert_eq!(names, [("計画", "plan.md"), ("図", "img/figure.png"), ("仕様", "src/score.abc"), ("メモ", "notes")]);
    }

    /// **A launch that meets a file the step decided no path for stops**, and names the step and the
    /// file; a test run, which names by samples, does not need one.
    #[test]
    fn a_file_with_no_path_is_refused_where_the_room_is_made() {
        let unplaced = RoomInput { port_id: 1, name: "計画".into(), room_path: None, held: RoomIn::Text("書く".into()) };
        let refused = Room::new(vec![unplaced.clone()], &[], Naming::Decided, "直す").unwrap_err().to_string();
        assert!(refused.contains("'直す'") && refused.contains("the input '計画'"), "{refused}");

        let mut file = read(7, "仕様", "docs/spec.json", false, "spec.json");
        file.room_path = None;
        let refused = Room::new(Vec::new(), &[file.clone()], Naming::Decided, "直す").unwrap_err().to_string();
        assert!(refused.contains("the file '仕様'"), "{refused}");

        let sampled = Room::new(vec![unplaced], &[file], Naming::Sample, "直す").unwrap();
        let names: Vec<&str> = sampled.files.iter().map(|f| f.placed_as.as_str()).collect();
        assert_eq!(names, ["file-1.md", "file-2.json"]);
    }

    /// **A test run's names are made up from the order of the files**, each keeping its extension, and
    /// read the same each time.
    #[test]
    fn a_test_run_names_each_file_after_its_order() {
        let made = || {
            Room::new(
                vec![
                    input(1, "計画", "plan.md", RoomIn::Text("書く".into())),
                    input(2, "図", "img/figure.png", RoomIn::Blob { blob_hash: "h".into(), filename: "secret-plan.PNG".into() }),
                ],
                &[read(7, "仕様", "docs/spec.json", false, "spec.json"), read(8, "メモ", "NOTES", true, "notes")],
                Naming::Sample,
                "直す",
            )
            .unwrap()
        };
        let room = made();
        let names: Vec<&str> = room.files.iter().map(|f| f.placed_as.as_str()).collect();
        assert_eq!(names, ["file-1.md", "file-2.PNG", "file-3.json", "file-4"]);
        assert_eq!(room, made(), "the same each time");
    }

    /// **A name of Amenbo's own keeps clear of every path taken**: the same file, a folder of one, and
    /// the same but for case are all passed over.
    #[test]
    fn a_name_of_amenbos_own_overlaps_no_path_taken() {
        let mut taken = vec!["EXIT.txt".to_string(), "exit-2.txt/a.md".to_string(), "out-1.txt".to_string()];
        assert_eq!(free_name("exit", ".txt", &mut taken), "exit-3.txt");
        assert_eq!(free_name("exit", ".txt", &mut taken), "exit-4.txt", "nor one it gave before");
        assert_eq!(free_name("out-2", ".txt", &mut taken), "out-2.txt");
        assert_eq!(taken.len(), 6);
    }

    /// **Everything is put down at its path inside the room**: a value as its text, a file as its bytes, a
    /// file to read as it stands in the working folder, and an optional one that is not there empty. The
    /// folders on the way to a path are made.
    #[test]
    fn the_files_are_put_down_at_their_paths_inside_the_room() {
        let dir = scratch("placed");
        let (room_dir, folder) = (dir.join("room"), dir.join("work"));
        std::fs::create_dir_all(&room_dir).unwrap();
        std::fs::create_dir_all(folder.join("docs")).unwrap();
        std::fs::write(folder.join("docs/spec.md"), "仕様です").unwrap();
        let blobs = BlobStore::at(dir.join("blobs"));
        let blob = blobs.ingest_bytes(b"\x89PNG").unwrap();
        let room = Room::new(
            vec![
                input(1, "計画", "plan.md", RoomIn::Text("書く".into())),
                input(2, "図", "img/a.png", RoomIn::Blob { blob_hash: blob.hash.clone(), filename: "a.png".into() }),
            ],
            &[read(7, "仕様", "docs/spec.md", false, "src/deep/spec.md"), read(8, "メモ", "notes.md", true, "notes.md")],
            Naming::Decided,
            "直す",
        )
        .unwrap();

        let placing = room.place(&room_dir, Some(folder.as_path()), &blobs).unwrap();

        assert!(placing.missing.is_empty());
        let at = |path: &str| std::fs::read(room_dir.join(path)).unwrap();
        assert_eq!(at("plan.md"), "書く".as_bytes());
        assert_eq!(at("img/a.png"), b"\x89PNG");
        assert_eq!(at("src/deep/spec.md"), "仕様です".as_bytes());
        assert_eq!(at("notes.md"), b"", "an optional file that is not there is put down empty");
        let mut listed: Vec<String> = std::fs::read_dir(&room_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        listed.sort();
        assert_eq!(listed, ["img", "notes.md", "plan.md", "src"], "nothing else");
        let reads: Vec<(Option<PathBuf>, bool)> = placing.placed.iter().map(|p| (p.read.clone(), p.emptied())).collect();
        assert_eq!(
            reads,
            [(None, false), (None, false), (Some(room_dir.join("src/deep/spec.md")), false), (None, true)],
            "where a file to read was put down is kept, and an input's is not"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **An output's file is looked up at its path inside the room**, folders and all.
    #[test]
    fn an_outputs_file_is_looked_up_at_its_path() {
        let dir = scratch("outs");
        std::fs::create_dir_all(dir.join("out/deep")).unwrap();
        std::fs::write(dir.join("out/deep/score.abc"), "X:1").unwrap();
        let outs = [
            RoomOut { exit_id: 1, port_id: 11, room: "out/deep/score.abc".into() },
            RoomOut { exit_id: 1, port_id: 12, room: "out/none.md".into() },
        ];

        let written = outs_written(&dir, &outs).unwrap();

        assert_eq!(written[0].written, Some(Written { path: dir.join("out/deep/score.abc"), size: 3 }));
        assert_eq!(written[1].written, None);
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
            vec![input(1, "計画", "plan.md", RoomIn::Text("書く".into()))],
            &[read(7, "仕様", "docs/spec.md", false, "spec.md"), read(8, "メモ", "notes.md", true, "notes.md")],
            Naming::Decided,
            "直す",
        )
        .unwrap();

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
