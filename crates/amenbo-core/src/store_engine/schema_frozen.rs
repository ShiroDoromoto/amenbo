//! The store's shape at each version of the chain, **frozen** — one file per version under
//! `schema_frozen/`, each holding exactly what [`super::schema::schema_sql`] emitted while that version
//! was the latest (`AMB-D-375`).
//!
//! **Why a file and not a derivation.** "What did a v7 store look like?" used to be answered by taking
//! today's registry and subtracting the columns the chain declares it added — which makes the answer only
//! as complete as the declarations, so a column that reached the registry without a step is invisible to
//! the subtraction *and* to anything built on it. The frozen text is the shape itself, and owes nothing to
//! what the chain says about it. The diffs between these files show why that matters: the column
//! `task.status_changed_at` is in the registry from v4 and gets its step at v6, and half the tables
//! here arrived with no step at all.
//!
//! **Append only.** A frozen version is never rewritten — rewriting one makes a past shape a lie. What a
//! change to the registry owes is a *new* file, and [`tests::the_latest_version_is_frozen`] is what makes
//! that debt come due: it goes red the moment the registry moves ahead of the newest frozen file. Paying
//! it is `make schema-freeze`, which writes the file, adds its arm below, and settles the table's newest
//! row onto the commit that froze it. The arms stay literal text, so freezing a version is still a
//! deliberate act that shows up in the diff.
//!
//! **Not the production genesis.** A new store is still born from the registry
//! ([`super::schema::schema_sql`] is the single source of truth, as `schema.rs` states); these files are
//! read by checks and test fixtures only, which is why the whole module is `cfg(test)` — a shipped binary
//! carries none of this text.
//!
//! **Where each file came from.** Each is the output of `schema_sql()` at the newest commit whose chain
//! ends at that version and whose steps are a prefix of today's (a commit whose chain was renumbered on
//! a branch describes a version that never was, and is skipped):
//!
//! | version | commit | |
//! |---|---|---|
//! | v3 | `620e56b` | the oldest shape this repository holds |
//! | v4 | `de0a774` | |
//! | v5 | `f56a34a` | |
//! | v6 | `2a0d731` | byte-identical to v5 — v6's step carries a column the registry already had |
//! | v7 | `afc5396` | |
//! | v8 | `c71e87a` | |
//! | v9 | `7db6826` | |
//! | v10 | `17e3897` | |
//! | v11 | `c232113` | |
//! | v12 | `6e84a48` | |
//! | v13 | `a96200f` | |
//! | v14 | `9742d7e` | |
//! | v15 | `a3cf923` | |
//! | v16 | `0a13ed9` | |
//! | v17 | `cc18302` | |
//! | v18 | `f109cb4` | |
//! | v19 | `4d13bc1` | |
//! | v20 | `5bc9cdb` | |
//! | v21 | `2675b16` | |
//! | v22 | `5b49ba2` | |
//! | v23 | `910af83` | |
//! | v24 | `964d407` | |
//! | v25 | `9ea2f96` | |
//! | v26 | `380dbe0` | |
//! | v27 | `e1ec66af` | |
//! | v28 | `5f89f011` | |
//! | v29 | `575a50d9` | |
//! | v30 | `ae72913d` | |
//! | v31 | `be7c758d` | |
//! | v32 | `a3d2d1dc` | |
//! | v33 | `c6ac8690` | |
//! | v34 | `ba72f5e8` | |
//! | v35 | `db093d70` | |
//! | v36 | `f2dea4fc` | |
//! | v37 | `958e57c1` | |
//! | v38 | `b92bf2b1` | |
//! | v39 | `366014aa` | |
//! | v40 | `d98556e9` | |
//! | v41 | `2dc1ebf9` | |
//! | v42 | `c44f9492` | |
//! | v43 | `b8e467ba` | |
//! | v44 | `e184f7b5` | |
//! | v45 | `0229e75c` | |
//! | v46 | `a49331d0` | |
//! | v47 | `01484c4b` | |
//! | v48 | `cf822bbb` | |
//! | v49 | `fccd5ed9` | |
//! | v50 | `bc019561` | |
//! | v51 | `6c923764` | |
//! | v52 | `be5654ba` | |
//! | v53 | `28657161` | |
//! | v54 | `845067ab` | |
//! | v55 | `fb753d55` | |
//! | v56 | `7095b4d5` | |
//! | v57 | `8956d5cc` | |
//! | v58 | `9ecf895d` | |
//! | v59 | `f3da3384` | |
//! | v60 | `91f47a16` | |
//! | v61 | `9fb4435f` | |
//! | v62 | `0be20665` | |
//! | v63 | `ca5a1b51` | byte-identical to v62 — v63's step rewrites a JSON column |
//! | v64 | `60cd2476` | |
//! | v65 | `e0eef244` | |
//! | v66 | `c21c7b73` | |
//! | v67 | `2f04afee` | |
//! | v68 | `d2564614` | |
//! | v69 | `99ef1790` | |
//! | v70 | `dd322701` | |
//! | v71 | `d7eb482e` | |
//! | v72 | `44287a2e` | |
//! | v73 | `dd05c1d2` | byte-identical to v72 (v73 rewrites words in rows) |
//! | v74 | `5a9d3898` | byte-identical to v73 (v74 names ways out in rows) |
//! | v75 | `4af540af` | |
//! | v76 | `8b81fb22` | |
//! | v77 | `5daaf186` | |
//! | v78 | `610fcf4e` | |
//! | v79 | `9e3a24e9` | |
//! | v80 | `331a15aa` | |
//! | v81 | `17ca96a29` | byte-identical to v80 (v81 rewrites words in rows) |
//! | v82 | `d63289449` | |
//! | v83 | `2b4a97dd5` | |
//! | v84 | `dfb3dfd44` | |
//! | v85 | `2a7e8d5ee` | |
//! | v86 | `edc43bf87` | |
//! | v87 | `6f2111a3c` | |
//! | v88 | `d20ffc48e` | |
//! | v89 | `04261eac9` | |
//! | v90 | `7f50e7a3c` | |
//! | v91 | `30b5b45a0` | |
//! | v92 | `560bb0bcd` | |
//! | v93 | `616ade38a` | |
//! | v94 | `32f2e306b` | |
//! | v95 | `829471869` | |
//! | v96 | `999591774` | |
//! | v97 | `d7f2d9b4e` | |
//! | v98 | `4a93280e9` | |
//! | v99 | `90d6eecd1` | |
//! | v100 | `b39733237` | |
//! | v101 | `41f060828` | |
//! | v102 | `7d45f0e29` | |
//! | v103 | `e73a96cdd` | |
//! | v104 | `3ec4c3d30` | |
//! | v105 | `a83344da4` | |
//! | v106 | `aa07bea97` | |
//! | v107 | `c6f8e260f` | |
//! | v108 | `41a2d9c1f` | |
//! | v109 | `a79319a2a` | |
//! | v110 | `39e1902e1` | |
//! | v111 | `e6af7a994` | |
//! | v112 | `ada05fd01` | |
//! | v113 | `4761da0a5` | |
//! | v114 | `4f4244d82` | |
//! | v115 | `126c11964` | |
//! | v116 | `eca9de7cf` | |
//! | v117 | `b12f8fb15` | |
//! | v118 | `d14931d3a` | |
//! | v119 | `e754977dd` | |
//! | v120 | `15cf64b1c` | |
//! | v121 | `faf6ce60d` | |
//! | v122 | `2f085ef78` | |
//! | v123 | `421fb8c86` | |
//! | v124 | `95e16ee03` | |
//! | v125 | `662859239` | |
//! | v126 | `878172c0d` | |
//! | v127 | `7903260a2` | byte-identical to v126 (v127 writes a role into rows) |
//! | v128 | `2e08db24f` | |
//! | v129 | `2ccfd4368` | |
//! | v130 | `2bf47bfb6` | |
//! | v131 | `7832ec016` | |
//! | v132 | `ba0f075db` | |
//! | v133 | `b21d558b6` | |
//! | v134 | `77a828aec` | |
//! | v135 | `31a69b56a` | |
//! | v136 | `4eeab7265` | |
//! | v137 | `f98b1675d` | |
//! | v138 | `fcc6092dc` | byte-identical to v137 (v138 takes a way out and a setting off rows) |
//! | v139 | `6be834266` | |
//! | v140 | `2214c7f16` | |
//! | v141 | `873594eac` | |
//! | v142 | `0a19096a2` | |
//! | v143 | `6411812e0` | |
//! | v144 | `b2ce5465d` | |
//! | v145 | `f31759cd6` | |
//! | v146 | `be3ed3d14` | |
//! | v147 | `d1cf35af2` | byte-identical to v146 (v147 rewrites ways out in rows) |
//! | v148 | `1c9b202c8` | byte-identical to v147 (v148 lets go of rows) |
//! | v149 | `dc620a34e` | |
//! | v150 | `1c21bee4b` | |
//! | v151 | `39e8efddd` | |
//! | v152 | `fbcb2e2d9` | byte-identical to v151 (v152 lays the file out; no table changes) |
//! | v153 | `4cd87763f` | byte-identical to v152 (v153 rewrites rows only) |
//! | v154 | `4a877f0e0` | |
//! | v155 | `28904e96d` | |
//! | v156 | `28f9dccf5` | |
//! | v157 | `af8c4b7a7` | |
//! | v158 | `52be4c261` | |
//! | v159 | `40088ffe8` | |
//! | v160 | `d0b4d7e65` | |
//! | v161 | `5635db930` | byte-identical to v160 (v161 renames rows only) |
//! | v162 | `a4516d0b3` | |
//! | v163 | `b74a64468` | byte-identical to v162 (v163 fills rows only) |
//! | v164 | `42382fddd` | |
//! | v165 | `f320110dd` | |
//! | v166 | `c60cc45fd` | |
//! | v167 | `433e7b218` | byte-identical to v166 (v167 rewrites rows only) |
//! | v168 | `725a11dde` | |
//! | v169 | `e05a86f02` | |
//! | v170 | `60fb2818d` | |
//! | v171 | `54910a1d9` | |
//! | v172 | `d99c39549` | |
//! | v173 | `1c5d076e6` | |
//! | v174 | `ba6964179` | |
//! | v175 | `32aa6111b` | |
//! | v176 | `02d6c72f4` | |
//! | v177 | `bad93effb` | |
//! | v178 | `96cab980e` | |
//! | v179 | `362b1fb5f` | |
//! | v180 | this commit | held equal to the live registry by the test below |
//!
//! [`super::migrate::BASELINE_VERSION`] itself is **not** here: this repository's history begins with the
//! chain already at [`OLDEST_FROZEN_VERSION`], so no build in it ever emitted a v2 store and there is no
//! shape to freeze. The interval below the oldest frozen version is out of scope for shape assertions —
//! what the baseline fixtures still exercise faithfully is the *data* the steps from there work on.

use super::migrate::{BASELINE_VERSION, LATEST_VERSION};

/// The oldest version this module can produce a shape for. Below it lies
/// [`BASELINE_VERSION`] — a version this repository's history never emitted (see the module doc).
pub const OLDEST_FROZEN_VERSION: i64 = 3;

/// A shape below the baseline names no store this build opens, so it would be a file nothing could ask
/// for. Held at compile time — the two constants move for unrelated reasons.
const _: () = assert!(OLDEST_FROZEN_VERSION >= BASELINE_VERSION);

/// The DDL a store carried at `version`, or `None` for a version with no frozen shape — the versions
/// below [`OLDEST_FROZEN_VERSION`], and the next one, until whoever moves the registry freezes it.
///
/// The arms are written out rather than generated: freezing a version is a deliberate act, and the
/// missing arm is what the check below names.
pub fn frozen(version: i64) -> Option<&'static str> {
    Some(match version {
        3 => include_str!("schema_frozen/v3.sql"),
        4 => include_str!("schema_frozen/v4.sql"),
        5 => include_str!("schema_frozen/v5.sql"),
        6 => include_str!("schema_frozen/v6.sql"),
        7 => include_str!("schema_frozen/v7.sql"),
        8 => include_str!("schema_frozen/v8.sql"),
        9 => include_str!("schema_frozen/v9.sql"),
        10 => include_str!("schema_frozen/v10.sql"),
        11 => include_str!("schema_frozen/v11.sql"),
        12 => include_str!("schema_frozen/v12.sql"),
        13 => include_str!("schema_frozen/v13.sql"),
        14 => include_str!("schema_frozen/v14.sql"),
        15 => include_str!("schema_frozen/v15.sql"),
        16 => include_str!("schema_frozen/v16.sql"),
        17 => include_str!("schema_frozen/v17.sql"),
        18 => include_str!("schema_frozen/v18.sql"),
        19 => include_str!("schema_frozen/v19.sql"),
        20 => include_str!("schema_frozen/v20.sql"),
        21 => include_str!("schema_frozen/v21.sql"),
        22 => include_str!("schema_frozen/v22.sql"),
        23 => include_str!("schema_frozen/v23.sql"),
        24 => include_str!("schema_frozen/v24.sql"),
        25 => include_str!("schema_frozen/v25.sql"),
        26 => include_str!("schema_frozen/v26.sql"),
        27 => include_str!("schema_frozen/v27.sql"),
        28 => include_str!("schema_frozen/v28.sql"),
        29 => include_str!("schema_frozen/v29.sql"),
        30 => include_str!("schema_frozen/v30.sql"),
        31 => include_str!("schema_frozen/v31.sql"),
        32 => include_str!("schema_frozen/v32.sql"),
        33 => include_str!("schema_frozen/v33.sql"),
        34 => include_str!("schema_frozen/v34.sql"),
        35 => include_str!("schema_frozen/v35.sql"),
        36 => include_str!("schema_frozen/v36.sql"),
        37 => include_str!("schema_frozen/v37.sql"),
        38 => include_str!("schema_frozen/v38.sql"),
        39 => include_str!("schema_frozen/v39.sql"),
        40 => include_str!("schema_frozen/v40.sql"),
        41 => include_str!("schema_frozen/v41.sql"),
        42 => include_str!("schema_frozen/v42.sql"),
        43 => include_str!("schema_frozen/v43.sql"),
        44 => include_str!("schema_frozen/v44.sql"),
        45 => include_str!("schema_frozen/v45.sql"),
        46 => include_str!("schema_frozen/v46.sql"),
        47 => include_str!("schema_frozen/v47.sql"),
        48 => include_str!("schema_frozen/v48.sql"),
        49 => include_str!("schema_frozen/v49.sql"),
        50 => include_str!("schema_frozen/v50.sql"),
        51 => include_str!("schema_frozen/v51.sql"),
        52 => include_str!("schema_frozen/v52.sql"),
        53 => include_str!("schema_frozen/v53.sql"),
        54 => include_str!("schema_frozen/v54.sql"),
        55 => include_str!("schema_frozen/v55.sql"),
        56 => include_str!("schema_frozen/v56.sql"),
        57 => include_str!("schema_frozen/v57.sql"),
        58 => include_str!("schema_frozen/v58.sql"),
        59 => include_str!("schema_frozen/v59.sql"),
        60 => include_str!("schema_frozen/v60.sql"),
        61 => include_str!("schema_frozen/v61.sql"),
        62 => include_str!("schema_frozen/v62.sql"),
        63 => include_str!("schema_frozen/v63.sql"),
        64 => include_str!("schema_frozen/v64.sql"),
        65 => include_str!("schema_frozen/v65.sql"),
        66 => include_str!("schema_frozen/v66.sql"),
        67 => include_str!("schema_frozen/v67.sql"),
        68 => include_str!("schema_frozen/v68.sql"),
        69 => include_str!("schema_frozen/v69.sql"),
        70 => include_str!("schema_frozen/v70.sql"),
        71 => include_str!("schema_frozen/v71.sql"),
        72 => include_str!("schema_frozen/v72.sql"),
        73 => include_str!("schema_frozen/v73.sql"),
        74 => include_str!("schema_frozen/v74.sql"),
        75 => include_str!("schema_frozen/v75.sql"),
        76 => include_str!("schema_frozen/v76.sql"),
        77 => include_str!("schema_frozen/v77.sql"),
        78 => include_str!("schema_frozen/v78.sql"),
        79 => include_str!("schema_frozen/v79.sql"),
        80 => include_str!("schema_frozen/v80.sql"),
        81 => include_str!("schema_frozen/v81.sql"),
        82 => include_str!("schema_frozen/v82.sql"),
        83 => include_str!("schema_frozen/v83.sql"),
        84 => include_str!("schema_frozen/v84.sql"),
        85 => include_str!("schema_frozen/v85.sql"),
        86 => include_str!("schema_frozen/v86.sql"),
        87 => include_str!("schema_frozen/v87.sql"),
        88 => include_str!("schema_frozen/v88.sql"),
        89 => include_str!("schema_frozen/v89.sql"),
        90 => include_str!("schema_frozen/v90.sql"),
        91 => include_str!("schema_frozen/v91.sql"),
        92 => include_str!("schema_frozen/v92.sql"),
        93 => include_str!("schema_frozen/v93.sql"),
        94 => include_str!("schema_frozen/v94.sql"),
        95 => include_str!("schema_frozen/v95.sql"),
        96 => include_str!("schema_frozen/v96.sql"),
        97 => include_str!("schema_frozen/v97.sql"),
        98 => include_str!("schema_frozen/v98.sql"),
        99 => include_str!("schema_frozen/v99.sql"),
        100 => include_str!("schema_frozen/v100.sql"),
        101 => include_str!("schema_frozen/v101.sql"),
        102 => include_str!("schema_frozen/v102.sql"),
        103 => include_str!("schema_frozen/v103.sql"),
        104 => include_str!("schema_frozen/v104.sql"),
        105 => include_str!("schema_frozen/v105.sql"),
        106 => include_str!("schema_frozen/v106.sql"),
        107 => include_str!("schema_frozen/v107.sql"),
        108 => include_str!("schema_frozen/v108.sql"),
        109 => include_str!("schema_frozen/v109.sql"),
        110 => include_str!("schema_frozen/v110.sql"),
        111 => include_str!("schema_frozen/v111.sql"),
        112 => include_str!("schema_frozen/v112.sql"),
        113 => include_str!("schema_frozen/v113.sql"),
        114 => include_str!("schema_frozen/v114.sql"),
        115 => include_str!("schema_frozen/v115.sql"),
        116 => include_str!("schema_frozen/v116.sql"),
        117 => include_str!("schema_frozen/v117.sql"),
        118 => include_str!("schema_frozen/v118.sql"),
        119 => include_str!("schema_frozen/v119.sql"),
        120 => include_str!("schema_frozen/v120.sql"),
        121 => include_str!("schema_frozen/v121.sql"),
        122 => include_str!("schema_frozen/v122.sql"),
        123 => include_str!("schema_frozen/v123.sql"),
        124 => include_str!("schema_frozen/v124.sql"),
        125 => include_str!("schema_frozen/v125.sql"),
        126 => include_str!("schema_frozen/v126.sql"),
        127 => include_str!("schema_frozen/v127.sql"),
        128 => include_str!("schema_frozen/v128.sql"),
        129 => include_str!("schema_frozen/v129.sql"),
        130 => include_str!("schema_frozen/v130.sql"),
        131 => include_str!("schema_frozen/v131.sql"),
        132 => include_str!("schema_frozen/v132.sql"),
        133 => include_str!("schema_frozen/v133.sql"),
        134 => include_str!("schema_frozen/v134.sql"),
        135 => include_str!("schema_frozen/v135.sql"),
        136 => include_str!("schema_frozen/v136.sql"),
        137 => include_str!("schema_frozen/v137.sql"),
        138 => include_str!("schema_frozen/v138.sql"),
        139 => include_str!("schema_frozen/v139.sql"),
        140 => include_str!("schema_frozen/v140.sql"),
        141 => include_str!("schema_frozen/v141.sql"),
        142 => include_str!("schema_frozen/v142.sql"),
        143 => include_str!("schema_frozen/v143.sql"),
        144 => include_str!("schema_frozen/v144.sql"),
        145 => include_str!("schema_frozen/v145.sql"),
        146 => include_str!("schema_frozen/v146.sql"),
        147 => include_str!("schema_frozen/v147.sql"),
        148 => include_str!("schema_frozen/v148.sql"),
        149 => include_str!("schema_frozen/v149.sql"),
        150 => include_str!("schema_frozen/v150.sql"),
        151 => include_str!("schema_frozen/v151.sql"),
        152 => include_str!("schema_frozen/v152.sql"),
        153 => include_str!("schema_frozen/v153.sql"),
        154 => include_str!("schema_frozen/v154.sql"),
        155 => include_str!("schema_frozen/v155.sql"),
        156 => include_str!("schema_frozen/v156.sql"),
        157 => include_str!("schema_frozen/v157.sql"),
        158 => include_str!("schema_frozen/v158.sql"),
        159 => include_str!("schema_frozen/v159.sql"),
        160 => include_str!("schema_frozen/v160.sql"),
        161 => include_str!("schema_frozen/v161.sql"),
        162 => include_str!("schema_frozen/v162.sql"),
        163 => include_str!("schema_frozen/v163.sql"),
        164 => include_str!("schema_frozen/v164.sql"),
        165 => include_str!("schema_frozen/v165.sql"),
        166 => include_str!("schema_frozen/v166.sql"),
        167 => include_str!("schema_frozen/v167.sql"),
        168 => include_str!("schema_frozen/v168.sql"),
        169 => include_str!("schema_frozen/v169.sql"),
        170 => include_str!("schema_frozen/v170.sql"),
        171 => include_str!("schema_frozen/v171.sql"),
        172 => include_str!("schema_frozen/v172.sql"),
        173 => include_str!("schema_frozen/v173.sql"),
        174 => include_str!("schema_frozen/v174.sql"),
        175 => include_str!("schema_frozen/v175.sql"),
        176 => include_str!("schema_frozen/v176.sql"),
        177 => include_str!("schema_frozen/v177.sql"),
        178 => include_str!("schema_frozen/v178.sql"),
        179 => include_str!("schema_frozen/v179.sql"),
        180 => include_str!("schema_frozen/v180.sql"),
        _ => return None,
    })
}

/// The DDL a store carried at `version`, for a caller that has no answer if it is missing.
#[track_caller]
pub fn frozen_or_panic(version: i64) -> &'static str {
    frozen(version).unwrap_or_else(|| {
        panic!(
            "v{version} has no frozen DDL. Versions below v{OLDEST_FROZEN_VERSION} were never emitted \
             by this repository's history; a version above it is one whose shape is waiting for \
             `make schema-freeze`"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The freeze debt, made due.** The newest frozen shape must be exactly what the registry emits
    /// today: touch the registry and this goes red until the version has been bumped and its shape
    /// written down. Without it the freezing stops silently the first time someone forgets, and every
    /// file here starts drifting from what it claims to describe.
    #[test]
    fn the_latest_version_is_frozen() {
        let frozen = frozen_or_panic(LATEST_VERSION);
        let live = super::super::schema::schema_sql();
        if frozen == live {
            return;
        }
        // Not `assert_eq!`: these are two whole schemas, and printing both leaves the one line that
        // actually moved buried in forty kilobytes. Name that line instead.
        let (at, was, now) = frozen
            .lines()
            .zip(live.lines())
            .enumerate()
            .find(|(_, (a, b))| a != b)
            .map_or((frozen.lines().count(), "<end of file>", "<more lines>"), |(i, (a, b))| (i + 1, a, b));
        panic!(
            "v{LATEST_VERSION} is frozen as something the registry no longer emits.\n\
             first divergence at line {at}:\n  frozen:   {was}\n  registry: {now}\n\
             If the registry moved on purpose, append a step (which bumps the version) and run \
             `make schema-freeze`. A frozen file is never edited in place — rewriting one makes a \
             past shape a lie."
        );
    }

    /// No gaps: every version from the oldest frozen one to the latest has a shape, so a fixture may ask
    /// for any version the chain passes through and a step is never tested against a shape two versions
    /// away from the one it runs on.
    #[test]
    fn every_version_the_chain_passes_through_has_a_shape() {
        for v in OLDEST_FROZEN_VERSION..=LATEST_VERSION {
            assert!(frozen(v).is_some(), "v{v} has no frozen DDL");
        }
    }

    /// Every frozen shape is a shape SQLite accepts — a file that does not apply is a record of nothing,
    /// and the fixtures built on it would fail far from the cause.
    #[test]
    fn every_frozen_shape_applies() {
        for v in OLDEST_FROZEN_VERSION..=LATEST_VERSION {
            let conn = rusqlite::Connection::open_in_memory().unwrap();
            conn.execute_batch(frozen_or_panic(v)).unwrap_or_else(|e| panic!("v{v}: {e}"));
        }
    }
}


