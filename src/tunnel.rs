#[derive(Clone, Default, PartialEq, Eq)]
pub struct Ssh {
    pub enabled: bool,
    pub host: String,
    pub port: String,
    pub user: String,
    pub identity: String,
    pub password: String,
    pub accept_new: bool,
}

use super::Profile;
#[cfg(unix)]
use anyhow::Context as _;
use anyhow::{Result, ensure};
#[cfg(unix)]
use std::{
    io::Read,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use std::{
    path::{Path, PathBuf},
    process::Child,
};

impl Ssh {
    pub fn validate(&self, destination: &str) -> Result<()> {
        if !self.enabled {
            return Ok(());
        }
        ensure!(
            cfg!(unix),
            "SSH forwarding currently requires macOS or Linux"
        );
        for name in [&self.host[..], destination] {
            ensure!(
                !name.is_empty()
                    && !name.starts_with('-')
                    && (name.parse::<std::net::IpAddr>().is_ok()
                        || name
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))),
                "Enter an SSH and database host without a scheme or port"
            );
        }
        ensure!(
            !self.user.is_empty()
                && !self.user.starts_with('-')
                && !self.user.contains(['@', '%'])
                && !self.user.contains(char::is_whitespace),
            "Enter an SSH username"
        );
        ensure!(
            self.port.parse::<u16>().is_ok_and(|p| p > 0),
            "SSH port must be between 1 and 65535"
        );
        ensure!(
            self.password.len() <= 1024 && !self.password.contains(['\r', '\n', '\0']),
            "SSH credentials require a single line up to 1024 bytes"
        );
        if !self.identity.is_empty() {
            ensure!(
                Path::new(&self.identity).is_absolute()
                    && !self.identity.contains('%')
                    && Path::new(&self.identity).is_file(),
                "Choose an existing SSH private key with an absolute path"
            );
        }
        Ok(())
    }
}

// Keep OpenSSH and the private socket alive for the entire SQLx session, including
// its independent connection used to cancel a running statement.
pub struct Tunnel {
    child: Child,
    dir: tempfile::TempDir,
    pub socket: PathBuf,
}
impl Drop for Tunnel {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Tunnel {
    pub fn directory(&self) -> &Path {
        self.dir.path()
    }
    pub fn start(profile: &Profile, port: u16) -> Result<Option<Self>> {
        if !profile.ssh.enabled {
            return Ok(None);
        }
        profile.ssh.validate(&profile.host)?;
        Self::launch(profile, port).map(Some)
    }
    #[cfg(not(unix))]
    fn launch(_: &Profile, _: u16) -> Result<Self> {
        anyhow::bail!("Unix domain sockets required")
    }
    #[cfg(unix)]
    fn launch(profile: &Profile, port: u16) -> Result<Self> {
        use std::os::unix::fs::PermissionsExt;
        let ssh = &profile.ssh;
        // Short paths are needed for sockaddr_un on macOS. No TCP port is
        // advertised on the client machine, even on loopback.
        let dir = tempfile::Builder::new()
            .prefix("lumadb-ssh-")
            .tempdir_in("/tmp")?;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
        let socket = dir.path().join(if profile.kind == "PostgreSQL" {
            format!(".s.PGSQL.{port}")
        } else {
            "mysql.sock".into()
        });
        let destination = if profile.host.contains(':') {
            format!("[{}]", profile.host)
        } else {
            profile.host.clone()
        };
        let mut cmd = Command::new("ssh");
        cmd.args([
            "-F",
            "/dev/null",
            "-N",
            "-T",
            "-a",
            "-x",
            "-o",
            "ExitOnForwardFailure=yes",
            "-o",
            "ServerAliveInterval=20",
            "-o",
            "ServerAliveCountMax=3",
            "-o",
            "NumberOfPasswordPrompts=1",
            "-o",
            "KbdInteractiveAuthentication=no",
            "-o",
            "UpdateHostKeys=no",
            "-o",
            "LogLevel=ERROR",
        ])
        .arg("-o")
        .arg(format!("ConnectTimeout={}", profile.timeout()))
        .arg("-o")
        .arg(if ssh.accept_new {
            "StrictHostKeyChecking=accept-new"
        } else {
            "StrictHostKeyChecking=yes"
        })
        .arg("-l")
        .arg(&ssh.user)
        .arg("-p")
        .arg(&ssh.port)
        .arg("-L")
        .arg(format!("{}:{destination}:{port}", socket.display()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
        #[cfg(test)]
        if let Some(file) = std::env::var_os("LUMA_TEST_KNOWN_HOSTS") {
            cmd.arg("-o")
                .arg(format!("UserKnownHostsFile={}", file.to_string_lossy()));
        }
        if !ssh.identity.is_empty() {
            cmd.arg("-i")
                .arg(&ssh.identity)
                .args(["-o", "IdentitiesOnly=yes"]);
        }
        let _secret = if ssh.password.is_empty() {
            cmd.args(["-o", "BatchMode=yes"]);
            None
        } else {
            // A key passphrase must never be offered as a login password.
            cmd.arg("-o").arg(if ssh.identity.is_empty() {
                "PreferredAuthentications=password"
            } else {
                "PreferredAuthentications=publickey"
            });
            Some(askpass(&mut cmd, dir.path(), &ssh.password)?)
        };
        let child = cmd
            .arg("--")
            .arg(&ssh.host)
            .spawn()
            .context("Could not start OpenSSH. Install the ssh client")?;
        let mut tunnel = Self { child, dir, socket };
        let start = Instant::now();
        loop {
            if tunnel.child.try_wait()?.is_some() {
                let mut error = String::new();
                if let Some(stream) = tunnel.child.stderr.take() {
                    let _ = stream.take(4096).read_to_string(&mut error);
                }
                anyhow::bail!("SSH connection failed · {}", error.trim());
            }
            if tunnel.socket.exists() {
                return Ok(tunnel);
            }
            ensure!(
                start.elapsed() < Duration::from_secs(profile.timeout()),
                "SSH connection timed out"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

#[cfg(unix)]
fn askpass(cmd: &mut Command, dir: &Path, secret: &str) -> Result<std::fs::File> {
    use std::{
        fs::{self, OpenOptions},
        io::Write,
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
    };
    let helper = dir.join("askpass");
    let pipe = dir.join("input");
    // Only a static helper and a FIFO are created. Secret bytes travel through
    // the kernel pipe, never in an argument, environment variable or disk file.
    fs::write(
        &helper,
        "#!/bin/sh\nIFS= read -r answer < \"$LUMA_SSH_PIPE\" || exit 1\nprintf '%s\\n' \"$answer\"\n",
    )?;
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700))?;
    ensure!(
        Command::new("mkfifo")
            .args(["-m", "600"])
            .arg(&pipe)
            .status()?
            .success(),
        "Cannot create SSH credential pipe"
    );
    let mut channel = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&pipe)?;
    writeln!(channel, "{secret}")?;
    cmd.env("SSH_ASKPASS", &helper)
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env("LUMA_SSH_PIPE", &pipe);
    Ok(channel)
}
