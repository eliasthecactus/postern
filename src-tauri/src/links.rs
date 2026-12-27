//! Who gets the links with which the website of a Secret Server starts a launcher. Normally that is Delinea's own
//! launcher. We take them over only when someone asks for that, and give them back afterwards.

/// Another program that has the links now, in the words of this system.
type Owner = Option<String>;

#[cfg(target_os = "macos")]
mod system {
    use std::sync::mpsc;

    use block2::RcBlock;
    use objc2::{rc::autoreleasepool, runtime::NSObjectProtocol, sel};
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSBundle, NSError, NSString, NSURL};

    use super::Owner;

    fn ours() -> Option<String> {
        let path = NSBundle::mainBundle().bundlePath().to_string();
        path.ends_with(".app").then_some(path)
    }

    fn current(scheme: &str) -> Option<String> {
        autoreleasepool(|_| {
            let link = NSURL::URLWithString(&NSString::from_str(&format!("{scheme}://launch")))?;
            Some(NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&link)?.path()?.to_string())
        })
    }

    pub fn owner(scheme: &str) -> Owner {
        current(scheme).filter(|o| Some(o) != ours().as_ref())
    }

    pub fn is_ours(scheme: &str) -> bool {
        current(scheme).is_some_and(|o| Some(o) == ours())
    }

    /// Someone else who wants the links, perhaps installed only after we got them.
    fn other(scheme: &str) -> Owner {
        let link = NSURL::URLWithString(&NSString::from_str(&format!("{scheme}://launch")))?;
        let workspace = NSWorkspace::sharedWorkspace();
        if !workspace.respondsToSelector(sel!(URLsForApplicationsToOpenURL:)) {
            return None;
        }
        let all = workspace.URLsForApplicationsToOpenURL(&link);
        all.iter().filter_map(|url| Some(url.path()?.to_string())).find(|path| Some(path) != ours().as_ref())
    }

    /// The system can ask the person first, so this waits.
    fn give(scheme: &str, path: &str) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        autoreleasepool(|_| {
            let workspace = NSWorkspace::sharedWorkspace();
            if !workspace.respondsToSelector(sel!(setDefaultApplicationAtURL:toOpenURLsWithScheme:completionHandler:)) {
                return Err("This needs macOS 12 or newer.".to_owned());
            }
            let done = RcBlock::new(move |error: *mut NSError| {
                // SAFETY: the system passes either nothing or a valid error.
                let problem = unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string());
                let _ = tx.send(problem.map_or(Ok(()), Err));
            });
            workspace.setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(
                &NSURL::fileURLWithPath(&NSString::from_str(path)),
                &NSString::from_str(scheme),
                Some(&done),
            );
            Ok(())
        })?;
        rx.recv_timeout(std::time::Duration::from_secs(120)).map_err(|_| "macOS did not answer.".to_owned())?
    }

    pub fn take(scheme: &str) -> Result<(), String> {
        give(scheme, &ours().ok_or("Only the installed app can take these links.")?)
    }

    pub fn give_back(scheme: &str, before: Owner) -> Result<(), String> {
        let before = before.filter(|path| std::path::Path::new(path).is_dir());
        match before.or_else(|| autoreleasepool(|_| other(scheme))) {
            Some(path) if is_ours(scheme) => give(scheme, &path),
            // Nobody else wants them, or someone else has them already. They still arrive here, and are refused.
            _ => Ok(()),
        }
    }
}

#[cfg(windows)]
mod system {
    use windows_registry::{CURRENT_USER, Result as Registry};

    use super::Owner;

    fn ours() -> Result<String, String> {
        let program = std::env::current_exe().map_err(|e| e.to_string())?;
        Ok(format!("\"{}\" \"%1\"", program.display()))
    }

    // Only what belongs to this person. What an installer has set up for everyone stays, and counts again as soon as
    // ours is gone.
    fn root(scheme: &str) -> String {
        format!("Software\\Classes\\{scheme}")
    }

    /// The uninstaller reads this, see `uninstall.nsh`.
    const BEFORE: &str = "Before Postern";

    fn command(scheme: &str) -> Option<String> {
        CURRENT_USER.open(format!("{}\\shell\\open\\command", root(scheme))).ok()?.get_string("").ok()
    }

    pub fn owner(scheme: &str) -> Owner {
        command(scheme).filter(|c| Ok(c) != ours().as_ref())
    }

    fn write(scheme: &str, command: &str) -> Registry<()> {
        let key = CURRENT_USER.create(root(scheme))?;
        key.set_string("", "URL:Secret Server Launcher")?;
        key.set_string("URL Protocol", "")?;
        CURRENT_USER.create(format!("{}\\shell\\open\\command", root(scheme)))?.set_string("", command)
    }

    pub fn is_ours(scheme: &str) -> bool {
        command(scheme).is_some_and(|c| Ok(c) == ours())
    }

    pub fn take(scheme: &str) -> Result<(), String> {
        let (ours, before) = (ours()?, owner(scheme));
        let write = || {
            if let Some(before) = before {
                CURRENT_USER.create(root(scheme))?.set_string(BEFORE, before)?;
            }
            write(scheme, &ours)
        };
        write().map_err(|e| e.to_string())
    }

    pub fn give_back(scheme: &str, before: Owner) -> Result<(), String> {
        if !is_ours(scheme) {
            return Ok(());
        }
        match before {
            Some(command) => write(scheme, &command).map(|()| {
                let _ = CURRENT_USER.create(root(scheme)).and_then(|key| key.remove_value(BEFORE));
            }),
            None => CURRENT_USER.remove_tree(root(scheme)),
        }
        .map_err(|e| e.to_string())
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod system {
    use std::{env, fs, path::PathBuf, process::Command};

    use super::Owner;

    fn file_name(scheme: &str) -> String {
        format!("postern-{scheme}.desktop")
    }

    fn file(scheme: &str) -> Result<PathBuf, String> {
        let data = env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|d| d.is_absolute());
        let data = data.or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".local/share")));
        Ok(data.ok_or("There is no home folder.")?.join("applications").join(file_name(scheme)))
    }

    fn xdg_mime(args: &[&str]) -> Result<String, String> {
        let out = Command::new("xdg-mime").args(args).output();
        let out = out.map_err(|_| "The program xdg-mime is missing. It is in the package xdg-utils.")?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        } else {
            Err(format!("xdg-mime failed: {}", String::from_utf8_lossy(&out.stderr).trim()))
        }
    }

    fn current(scheme: &str) -> Option<String> {
        xdg_mime(&["query", "default", &format!("x-scheme-handler/{scheme}")]).ok().filter(|o| !o.is_empty())
    }

    pub fn owner(scheme: &str) -> Owner {
        current(scheme).filter(|o| *o != file_name(scheme))
    }

    pub fn is_ours(scheme: &str) -> bool {
        current(scheme).is_some_and(|o| o == file_name(scheme)) && file(scheme).is_ok_and(|f| f.exists())
    }

    pub fn take(scheme: &str) -> Result<(), String> {
        // An AppImage runs from a folder that is gone afterwards.
        let program = env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| env::current_exe().ok());
        let program = program.ok_or("This program does not know where it is.")?;
        let mut quoted = String::new();
        for c in program.to_string_lossy().chars() {
            // Quoted twice: once for the command, and once for the file format.
            match c {
                '"' | '`' | '$' => quoted.extend(['\\', '\\', c]),
                '\\' => quoted.push_str("\\\\\\\\"),
                '%' => quoted.push_str("%%"),
                c => quoted.push(c),
            }
        }
        let file = file(scheme)?;
        // With `TryExec`, desktops skip this file when Postern is not there any more.
        let program = program.to_string_lossy().replace('\\', "\\\\");
        let entry = format!(
            "[Desktop Entry]\nType=Application\nName=Postern\nNoDisplay=true\nTryExec={program}\n\
             Exec=\"{quoted}\" %u\nMimeType=x-scheme-handler/{scheme};\n"
        );
        let failed = |e: std::io::Error| e.to_string();
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir).map_err(failed)?;
        }
        fs::write(&file, entry).map_err(failed)?;
        xdg_mime(&["default", &file_name(scheme), &format!("x-scheme-handler/{scheme}")]).map(drop)
    }

    pub fn give_back(scheme: &str, before: Owner) -> Result<(), String> {
        let ours = is_ours(scheme);
        let file = file(scheme)?;
        if file.exists() {
            fs::remove_file(file).map_err(|e| e.to_string())?;
        }
        match before {
            Some(before) if ours => xdg_mime(&["default", &before, &format!("x-scheme-handler/{scheme}")]).map(drop),
            _ => Ok(()),
        }
    }
}

pub use system::{give_back, is_ours, owner, take};

#[cfg(test)]
mod tests {
    /// Changes the settings of the person who runs it, so it wants to be asked for. CI does on Windows and Linux.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn links_are_taken_and_given_back() {
        if std::env::var_os("CI").is_none() {
            return;
        }
        let scheme = "postern-test-link";
        assert!(!super::is_ours(scheme));
        super::take(scheme).unwrap();
        assert!(super::is_ours(scheme));
        assert_eq!(super::owner(scheme), None, "we are not our own predecessor");
        super::give_back(scheme, None).unwrap();
        assert!(!super::is_ours(scheme));
    }
}
