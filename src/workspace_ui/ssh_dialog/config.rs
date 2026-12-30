//! Read-only OpenSSH suggestions. Never run Match exec, ProxyCommand, or
//! expand shell expressions. Pins and credentials are entered separately.
use std::{
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Config {
    pub aliases: Vec<String>,
    parsed: auraterm_protocols::openssh::OpenSshConfig,
    home: PathBuf,
}

#[derive(Default, Debug)]
pub(super) struct Target {
    pub host: String,
    pub user: String,
    pub port: u16,
    pub key: Option<PathBuf>,
    jump: Option<String>,
}

impl Config {
    pub fn load() -> Self {
        let Some(home) = std::env::home_dir() else {
            return Self::default();
        };
        let path = home.join(".ssh/config");
        let mut data = String::new();
        let Ok(file) = std::fs::File::open(path) else {
            return Self::default();
        };
        const LIMIT: u64 = 1024 * 1024;
        if !matches!(file.take(LIMIT+1).read_to_string(&mut data),Ok(n) if n<=LIMIT as usize) {
            return Self::default();
        }
        Self::parse(&data, &home)
    }

    fn parse(data: &str, home: &Path) -> Self {
        let mut warnings = Vec::new();
        let parsed = auraterm_protocols::openssh::OpenSshConfig::parse(data, &mut warnings);
        let mut aliases = parsed.aliases(&mut warnings);
        aliases.sort();
        Self {
            home: home.into(),
            parsed,
            aliases,
        }
    }

    fn target(&self, alias: &str) -> Result<Target, &'static str> {
        let opts = self.parsed.options_for(alias);
        let host = opts
            .get("hostname")
            .map(String::as_str)
            .unwrap_or(alias)
            .replace("%h", alias);
        let user = opts
            .get("user")
            .map(String::as_str)
            .unwrap_or_default()
            .to_string();
        let port = opts
            .get("port")
            .map(String::as_str)
            .unwrap_or("22")
            .parse()
            .ok()
            .filter(|p| *p > 0)
            .ok_or("Invalid SSH port")?;
        let key = opts
            .get("identityfile")
            .filter(|s| !s.eq_ignore_ascii_case("none"))
            .and_then(|path| {
                let path = path.replace("%h", &host).replace("%r", &user);
                auraterm_protocols::openssh::identity_path(&path, Some(&self.home))
            });
        let jump = opts
            .get("proxyjump")
            .filter(|s| !s.eq_ignore_ascii_case("none"))
            .map(|s| s.to_string());
        Ok(Target {
            host,
            user,
            port,
            key,
            jump,
        })
    }

    pub fn route(&self, alias: &str) -> Result<Vec<Target>, &'static str> {
        let target = self.target(alias)?;
        let mut result = vec![];
        self.jumps(&target, &mut vec![alias.to_lowercase()], &mut result)?;
        result.insert(0, target);
        Ok(result)
    }
    fn jumps(
        &self,
        target: &Target,
        visiting: &mut Vec<String>,
        result: &mut Vec<Target>,
    ) -> Result<(), &'static str> {
        if let Some(jump) = &target.jump {
            for hop in jump.split(',').map(str::trim) {
                if result.len() + visiting.len() > 8 {
                    return Err("At most 8 jump hosts");
                }
                let hop = hop.strip_prefix("ssh://").unwrap_or(hop);
                let draft = super::super::new_session::quick::address(hop)
                    .map_err(|_| "Invalid ProxyJump in SSH config")?;
                let name = draft.host.to_lowercase();
                if visiting.contains(&name) {
                    return Err("Invalid ProxyJump in SSH config");
                }
                let mut node = self.target(&draft.host)?;
                if !draft.user.is_empty() {
                    node.user = draft.user;
                }
                let addr = hop.rsplit('@').next().unwrap_or(hop);
                if addr.contains("]:") || addr.matches(':').count() == 1 {
                    node.port = draft.port;
                }
                visiting.push(name);
                self.jumps(&node, visiting, result)?;
                visiting.pop();
                result.push(node);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aliases_apply_in_order_and_never_execute_directives() {
        let config = Config::parse(
            r#"
Host work prod
  HostName=%h.internal
  User deploy
  Port 2222
  IdentityFile "~/.ssh/my key" # spaces
  ProxyJump bob@edge:2022,gate
Host edge
  HostName 192.0.2.10
Host * !gate
  User fallback
  Port 2200
Match exec "false"
  User ignored
"#,
            Path::new("/home/test"),
        );
        assert_eq!(config.aliases, ["edge", "prod", "work"]);
        let r = config.route("work").unwrap();
        assert_eq!(r[0].host, "work.internal");
        assert_eq!(r[0].user, "deploy");
        assert_eq!(r[0].port, 2222);
        assert_eq!(
            r[0].key.as_deref(),
            Some(Path::new("/home/test/.ssh/my key"))
        );
        assert_eq!(r[1].host, "192.0.2.10");
        assert_eq!(r[1].user, "bob");
        assert_eq!(r[1].port, 2022);
        assert_eq!(r[2].port, 22);
        assert_eq!(r[2].user, "");
    }
}
