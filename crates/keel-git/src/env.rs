use std::ffi::OsString;

/// The environment of the user's interactive login shell, so that an app started
/// from the Finder sees the same `PATH`, `SSH_AUTH_SOCK`, … as a terminal.
///
/// `None` on Windows (the process environment is already right there) and when
/// the shell fails or takes too long.
pub fn login_env() -> Option<Vec<(OsString, OsString)>> {
    #[cfg(unix)]
    {
        let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/zsh".into());
        unix::read(&shell, std::time::Duration::from_secs(5))
    }
    #[cfg(not(unix))]
    None
}

#[cfg(unix)]
mod unix {
    use std::ffi::{OsStr, OsString};
    use std::os::unix::ffi::OsStringExt;
    use std::process::Command;
    use std::time::Duration;

    const MARKER: &str = "__KEEL_ENV__";

    pub fn read(shell: &OsStr, timeout: Duration) -> Option<Vec<(OsString, OsString)>> {
        let mut command = Command::new(shell);
        command.args(["-i", "-l", "-c"]).arg(format!(
            "printf %s {MARKER}; /usr/bin/env -0; printf %s {MARKER}"
        ));
        let finished = crate::process::run(command, None, timeout, None, None).ok()?;
        finished.status?;
        parse(&finished.stdout)
    }

    /// Takes what is between the markers; shell startup files may print anything
    /// before and after.
    fn parse(output: &[u8]) -> Option<Vec<(OsString, OsString)>> {
        let find = |haystack: &[u8]| {
            haystack
                .windows(MARKER.len())
                .position(|window| window == MARKER.as_bytes())
        };
        let start = find(output)? + MARKER.len();
        let block = &output[start..start + find(&output[start..])?];
        let vars: Vec<_> = block
            .split(|&byte| byte == 0)
            .filter_map(|entry| {
                let eq = entry.iter().position(|&byte| byte == b'=')?;
                Some((
                    OsString::from_vec(entry[..eq].to_vec()),
                    OsString::from_vec(entry[eq + 1..].to_vec()),
                ))
            })
            .collect();
        (!vars.is_empty()).then_some(vars)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn ignores_shell_noise_and_keeps_multiline_values() {
            let output = format!("motd\n{MARKER}PATH=/a:/b\0X=1=2\nnext\0{MARKER}bye");
            let vars = parse(output.as_bytes()).unwrap();
            assert_eq!(vars[0], ("PATH".into(), "/a:/b".into()));
            assert_eq!(vars[1], ("X".into(), "1=2\nnext".into()));
            assert!(parse(b"no markers").is_none());
        }

        #[test]
        fn reads_a_real_shell() {
            let vars = read(OsStr::new("/bin/sh"), Duration::from_secs(5)).unwrap();
            assert!(vars.iter().any(|(name, _)| name == "PATH"));
        }
    }
}
