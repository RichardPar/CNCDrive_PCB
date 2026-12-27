//! Loading a whole board from a zip of plot files, as KiCad users tend to have.
//!
//! Everything is read in memory; nothing from the archive is written to disk.

use std::io::{Cursor, Read};

use zip::ZipArchive;

use crate::project::{Content, DesignFile, Role};

const MAX_ENTRIES: usize = 500;
const MAX_FILE: u64 = 32 * 1024 * 1024;
const MAX_TOTAL: u64 = 96 * 1024 * 1024;

#[derive(Debug, Default)]
pub struct Archive {
    pub files: Vec<DesignFile>,
    /// Files that were wanted but could not be loaded.
    pub problems: Vec<String>,
    /// How many files were left out as not needed for milling.
    pub skipped: usize,
}

/// Take the copper, outline and drill files out of a zip.
///
/// If no file can be recognised as copper, every Gerber is kept (as ignored)
/// so that its role can be chosen by hand.
pub fn load_zip(bytes: &[u8]) -> Result<Archive, String> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("not a readable zip file ({e})"))?;
    if zip.len() > MAX_ENTRIES {
        return Err(format!("the zip holds more than {MAX_ENTRIES} files"));
    }
    let mut out = Archive::default();
    let mut unused = Vec::new();
    let mut total = 0;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|e| format!("cannot unpack the zip ({e})"))?;
        if entry.is_dir() {
            continue;
        }
        let path = entry.name().map_err(|e| format!("cannot read a file name in the zip ({e})"))?.replace('\\', "/");
        let name = path.rsplit('/').next().unwrap_or_default().to_string();
        // Hidden files, and the copies macOS adds beside each file.
        if name.starts_with('.') || path.starts_with("__MACOSX/") {
            continue;
        }
        // The size in the header cannot be trusted, so count what comes out.
        let mut data = Vec::new();
        entry.take(MAX_FILE + 1).read_to_end(&mut data).map_err(|e| format!("{name}: cannot unpack ({e})"))?;
        total += data.len() as u64;
        if total > MAX_TOTAL {
            return Err("the zip unpacks to too much data".into());
        }
        if data.len() as u64 > MAX_FILE {
            out.skipped += 1;
            continue;
        }
        let text = String::from_utf8_lossy(&data);
        match DesignFile::load(&name, &text) {
            Ok(f) if f.role == Role::Ignore => unused.push(f),
            Ok(f) if out.files.iter().any(|x| x.name == f.name) => {
                out.problems.push(format!("{}: in the zip more than once; only the first was loaded", f.name));
            }
            Ok(f) => out.files.push(f),
            Err(e) if wanted(&name, &text) => out.problems.push(format!("{name}: {e}")),
            Err(_) => out.skipped += 1,
        }
    }
    if !out.files.iter().any(|f| matches!(f.role, Role::TopCopper | Role::BottomCopper)) {
        out.files.extend(unused.extract_if(.., |f| matches!(f.content, Content::Gerber(_))));
    }
    out.skipped += unused.len();
    if out.files.is_empty() && out.problems.is_empty() {
        return Err("no Gerber or Excellon drill files in the zip".into());
    }
    Ok(out)
}

/// Whether a file that failed to parse is one the user needs to hear about.
fn wanted(name: &str, text: &str) -> bool {
    let ext = name.rsplit('.').next().unwrap_or_default().to_lowercase();
    matches!(ext.as_str(), "drl" | "xln" | "gtl" | "gbl" | "gko" | "gm1" | "gml")
        || ["_cu.", ".cu.", "edge_cuts", "edge.cuts"].iter().any(|p| name.to_lowercase().contains(p))
        || text.contains("TF.FileFunction,Copper")
        || text.contains("TF.FileFunction,Profile")
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use zip::write::SimpleFileOptions;

    use super::*;

    const COPPER: &str = "%FSLAX46Y46*%\n%MOMM*%\n%ADD10C,0.5*%\nD10*\nX0Y0D02*\nX1000000Y0D01*\nM02*\n";
    const DRILL: &str = "M48\nMETRIC\nT1C0.800\n%\nT1\nX1.0Y1.0\nM30\n";

    fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in files {
            w.start_file(*name, SimpleFileOptions::default()).unwrap();
            w.write_all(text.as_bytes()).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    #[test]
    fn a_kicad_plot_folder_loads() {
        let a = load_zip(&zip_of(&[
            ("plot/board-F_Cu.gtl", COPPER),
            ("plot/board-F_Mask.gts", COPPER),
            ("plot/board-Edge_Cuts.gm1", COPPER),
            ("plot/board-PTH.drl", DRILL),
            ("plot/board-job.gbrjob", "{}"),
            ("__MACOSX/plot/._board-F_Cu.gtl", "junk"),
        ]))
        .unwrap();
        let got: Vec<_> = a.files.iter().map(|f| (f.name.as_str(), f.role)).collect();
        assert_eq!(
            got,
            [("board-F_Cu.gtl", Role::TopCopper), ("board-Edge_Cuts.gm1", Role::Outline), ("board-PTH.drl", Role::Drill)]
        );
        assert_eq!(a.skipped, 2);
        assert!(a.problems.is_empty());
    }

    #[test]
    fn unrecognised_names_are_kept_for_the_user_to_assign() {
        let a = load_zip(&zip_of(&[("one.gbr", COPPER), ("two.gbr", COPPER)])).unwrap();
        assert_eq!(a.files.len(), 2);
        assert!(a.files.iter().all(|f| f.role == Role::Ignore));
    }

    #[test]
    fn a_broken_copper_file_is_reported() {
        let a = load_zip(&zip_of(&[("b-F_Cu.gtl", "nonsense"), ("b.drl", DRILL)])).unwrap();
        assert_eq!(a.files.len(), 1);
        assert!(a.problems[0].starts_with("b-F_Cu.gtl:"));
    }

    #[test]
    fn rubbish_is_refused() {
        assert!(load_zip(b"not a zip").is_err());
        assert!(load_zip(&zip_of(&[("readme.txt", "hello")])).is_err());
    }
}
