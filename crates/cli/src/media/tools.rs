use crate::Result;
use std::{
    env,
    path::{Path, PathBuf},
};

pub(super) struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

impl Tools {
    pub fn discover() -> Result<Self> {
        let exe = env::current_exe()?;
        let root = exe.parent().ok_or("cannot locate the importer directory")?;
        Self::at(root)
    }

    fn at(root: &Path) -> Result<Self> {
        let dir = root.join("media-tools");
        let bundled = dir.try_exists()? || root.join("qualix-importer.json").try_exists()?;
        let program = |name: &str| -> Result<PathBuf> {
            let file = format!("{name}{}", env::consts::EXE_SUFFIX);
            if bundled {
                let path = dir.join(file);
                if !path.is_file() {
                    return Err(
                        format!("incomplete importer bundle: missing {}", path.display()).into(),
                    );
                }
                Ok(path)
            } else {
                Ok(PathBuf::from(file))
            }
        };
        Ok(Self {
            ffmpeg: program("ffmpeg")?,
            ffprobe: program("ffprobe")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn standalone_uses_path_and_bundle_requires_both_local_programs() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let file = |name: &str| PathBuf::from(format!("{name}{}", env::consts::EXE_SUFFIX));
        let standalone = Tools::at(root).unwrap();
        assert_eq!(standalone.ffprobe, file("ffprobe"));
        assert_eq!(standalone.ffmpeg, file("ffmpeg"));

        let dir = root.join("media-tools");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(file("ffmpeg")), []).unwrap();
        assert!(
            Tools::at(root)
                .err()
                .unwrap()
                .to_string()
                .contains("ffprobe")
        );
        fs::write(dir.join(file("ffprobe")), []).unwrap();
        let bundled = Tools::at(root).unwrap();
        assert_eq!(bundled.ffmpeg, dir.join(file("ffmpeg")));
        assert_eq!(bundled.ffprobe, dir.join(file("ffprobe")));

        fs::remove_dir_all(dir).unwrap();
        fs::write(root.join("qualix-importer.json"), "{}").unwrap();
        assert!(Tools::at(root).is_err());
    }
}
