use super::*;

impl Server {
    /// Adds a one-use launcher code. More than one code can be pending so the
    /// built-in window and a browser can sign in during the same launch.
    /// Callers must already have passed the bearer-authentication boundary.
    pub fn issue_desktop_login(&self, code: &str) -> Result<(), &'static str> {
        if code.len() != 64 || !code.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("desktop login code must be 64 hexadecimal characters");
        }
        let token = self
            .auth_token
            .as_ref()
            .ok_or("server authentication is not configured")?;
        let now = std::time::Instant::now();
        let mut logins = self.desktop_login.lock().expect("desktop login lockable");
        logins.retain(|login| now < login.expires_at);
        const MAX_PENDING: usize = 8;
        if logins.len() >= MAX_PENDING {
            logins.remove(0);
        }
        logins.push(DesktopLogin {
            code: code.to_owned(),
            token: token.expose_for_desktop_login().to_owned(),
            expires_at: now + std::time::Duration::from_secs(120),
        });
        Ok(())
    }
    pub(super) fn redeem_desktop_login(&self, code: &str) -> Option<String> {
        let now = std::time::Instant::now();
        let mut logins = self.desktop_login.lock().expect("desktop login lockable");
        logins.retain(|login| now < login.expires_at);
        let index = logins
            .iter()
            .position(|login| desktop_login_code_matches(&login.code, code))?;
        Some(logins.remove(index).token)
    }
    /// Installs the HTTP bearer credential before serving. The configured
    /// credential is required whenever real tools or a provider are enabled.
    pub fn set_auth_token(&mut self, token: &str) -> Result<(), &'static str> {
        self.auth_token = Some(AuthToken::parse(token)?);
        Ok(())
    }
    /// Marks the authenticated desktop composition. A standalone server can
    /// advertise the native folder chooser; Windows Beta gets workspace
    /// file creation and MXC PowerShell without the standalone strict
    /// server's prompts.
    pub fn set_desktop_launcher(&mut self) {
        self.desktop_launcher = true;
    }
}

pub(super) fn desktop_login_code_matches(expected: &str, candidate: &str) -> bool {
    let expected = expected.as_bytes();
    let candidate = candidate.as_bytes();
    expected.len() == candidate.len()
        && expected
            .iter()
            .zip(candidate)
            .fold(0u8, |difference, (left, right)| difference | (left ^ right))
            == 0
}
