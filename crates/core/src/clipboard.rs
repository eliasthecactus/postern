//! The clipboard, and the care that copied secrets need.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::error::{Error, Result};

/// A picture as rows of red, green, blue and alpha, from the top.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

/// What a clipboard holds: one of the three.
#[derive(Default)]
struct Held {
    text: String,
    files: Vec<PathBuf>,
    picture: Option<Picture>,
}

pub struct Clipboard {
    /// Stands in for the system clipboard, so that tests leave the real one alone.
    memory: Option<Mutex<Held>>,
    /// Digest of the last secret that was copied from the vault.
    secret: Mutex<Option<[u8; 32]>>,
}

fn unavailable(e: arboard::Error) -> Error {
    Error::Io(format!("The clipboard is not available: {e}"))
}

impl Clipboard {
    pub fn system() -> Arc<Self> {
        Arc::new(Self { memory: None, secret: Mutex::default() })
    }

    pub fn in_memory() -> Arc<Self> {
        Arc::new(Self { memory: Some(Mutex::default()), secret: Mutex::default() })
    }

    pub fn read(&self) -> String {
        match &self.memory {
            Some(held) => held.lock().unwrap().text.clone(),
            None => arboard::Clipboard::new().and_then(|mut c| c.get_text()).unwrap_or_default(),
        }
    }

    /// The text for a server that takes it without being asked to. A secret from the vault is held back.
    pub fn read_to_share(&self) -> String {
        let text = self.read();
        let secret = *self.secret.lock().unwrap() == Some(Sha256::digest(text.as_bytes()).into());
        if secret { String::new() } else { text }
    }

    pub fn write(&self, text: &str) -> Result<()> {
        self.put(text, false)
    }

    /// Files and folders that were copied in the file manager.
    pub fn read_files(&self) -> Vec<PathBuf> {
        match &self.memory {
            Some(held) => held.lock().unwrap().files.clone(),
            None => arboard::Clipboard::new().and_then(|mut c| c.get().file_list()).unwrap_or_default(),
        }
    }

    pub fn write_files(&self, files: &[PathBuf]) -> Result<()> {
        if let Some(memory) = &self.memory {
            *memory.lock().unwrap() = Held { files: files.to_vec(), ..Held::default() };
            return Ok(());
        }
        arboard::Clipboard::new().and_then(|mut c| c.set().file_list(files)).map_err(unavailable)
    }

    pub fn read_picture(&self) -> Option<Picture> {
        if let Some(held) = &self.memory {
            return held.lock().unwrap().picture.clone();
        }
        let image = arboard::Clipboard::new().and_then(|mut c| c.get_image()).ok()?;
        Some(Picture { width: image.width, height: image.height, pixels: image.bytes.into_owned() })
    }

    pub fn write_picture(&self, picture: Picture) -> Result<()> {
        if let Some(memory) = &self.memory {
            *memory.lock().unwrap() = Held { picture: Some(picture), ..Held::default() };
            return Ok(());
        }
        let Picture { width, height, pixels } = picture;
        let image = arboard::ImageData { width, height, bytes: pixels.into() };
        arboard::Clipboard::new().and_then(|mut c| c.set_image(image)).map_err(unavailable)
    }

    /// Copies a secret and takes it off the clipboard again after `seconds`, if it is still there.
    pub fn write_secret(self: &Arc<Self>, text: Zeroizing<String>, seconds: u32) -> Result<()> {
        self.put(&text, true)?;
        *self.secret.lock().unwrap() = Some(Sha256::digest(text.as_bytes()).into());
        if seconds > 0 {
            let clipboard = self.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(u64::from(seconds)));
                if clipboard.read() == *text {
                    clipboard.clear();
                }
            });
        }
        Ok(())
    }

    fn clear(&self) {
        match &self.memory {
            Some(held) => *held.lock().unwrap() = Held::default(),
            None => {
                let _ = arboard::Clipboard::new().and_then(|mut c| c.clear());
            }
        }
    }

    /// `concealed` keeps the text out of clipboard history tools that honour the platform's marker.
    fn put(&self, text: &str, concealed: bool) -> Result<()> {
        if let Some(memory) = &self.memory {
            *memory.lock().unwrap() = Held { text: text.to_owned(), ..Held::default() };
            return Ok(());
        }
        let mut clipboard = arboard::Clipboard::new().map_err(unavailable)?;
        let mut set = clipboard.set();
        if concealed {
            #[cfg(target_os = "macos")]
            {
                use arboard::SetExtApple;
                set = set.exclude_from_history();
            }
            #[cfg(windows)]
            {
                use arboard::SetExtWindows;
                set = set.exclude_from_history().exclude_from_cloud().exclude_from_monitoring();
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                use arboard::SetExtLinux;
                set = set.exclude_from_history();
            }
        }
        set.text(text.to_owned()).map_err(unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copied_secret_is_not_shared_and_disappears() {
        let clipboard = Clipboard::in_memory();
        clipboard.write("plain").unwrap();
        assert_eq!(clipboard.read_to_share(), "plain");
        clipboard.write_secret(Zeroizing::new("hunter2".into()), 1).unwrap();
        assert_eq!(clipboard.read(), "hunter2");
        assert_eq!(clipboard.read_to_share(), "");
        std::thread::sleep(std::time::Duration::from_millis(1300));
        assert_eq!(clipboard.read(), "");
    }

    #[test]
    fn newer_text_survives_the_clean_up() {
        let clipboard = Clipboard::in_memory();
        clipboard.write_secret(Zeroizing::new("hunter2".into()), 1).unwrap();
        clipboard.write("something else").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1300));
        assert_eq!(clipboard.read(), "something else");
    }
}
