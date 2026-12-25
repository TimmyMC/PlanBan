use std::{fs, io, path::Path};

fn recycle(root: &Path) -> io::Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if reusable(&entry) {
            for child in fs::read_dir(entry.path())? {
                let child = child?;
                if child.file_type()?.is_dir() {
                    fs::remove_dir_all(child.path())?;
                } else {
                    fs::remove_file(child.path())?;
                }
            }
        }
    }
    Ok(())
}


#[cfg(test)]
use crate::fixtures::{listed_dir, listed_file};

fn reusable(entry: &std::fs::DirEntry) -> bool {
    entry.file_type().is_ok_and(|kind| !kind.is_symlink())
}
#[test]
fn entries() {
    assert!(listed_dir());
}
