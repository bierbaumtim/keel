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
        let rest = output.get(find(output)? + MARKER.len()..)?;
        let block = rest.get(..find(rest)?)?;
        let vars: Vec<_> = block
            .split(|&byte| byte == 0)
            .filter_map(|entry| {
                let mut parts = entry.splitn(2, |&byte| byte == b'=');
                let (name, value) = (parts.next()?, parts.next()?);
                Some((
                    OsString::from_vec(name.to_vec()),
                    OsString::from_vec(value.to_vec()),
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
            let output = format!("motd\n{MARKER}PATH=/a:/b\0X=1=2\nnext\0no-value\0{MARKER}bye");
            let vars = parse(output.as_bytes()).unwrap();
            assert_eq!(vars[0], ("PATH".into(), "/a:/b".into()));
            assert_eq!(vars[1], ("X".into(), "1=2\nnext".into()));
            // What is not `name=value` is left out.
            assert_eq!(vars.len(), 2);
            assert!(parse(b"no markers").is_none());
        }

        #[test]
        fn reads_a_real_shell() {
            let vars = read(OsStr::new("/bin/sh"), Duration::from_secs(5)).unwrap();
            assert!(vars.iter().any(|(name, _)| name == "PATH"));
        }
    }
}
