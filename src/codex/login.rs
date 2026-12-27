//! Validate the OAuth handoff without reconstructing the URL supplied by Codex.

use url::Url;

pub(super) fn trusted_authorization_url(input: &str) -> bool {
    if !input.starts_with("https://auth.openai.com/oauth/authorize?")
        || input.len() > 16 * 1024
        || !input
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !matches!(byte, b'"' | b'\\'))
    {
        return false;
    }

    let Ok(url) = Url::parse(input) else {
        return false;
    };
    if url.fragment().is_some() || url.as_str() != input {
        return false;
    }

    let mut redirects = url
        .query_pairs()
        .filter(|(key, _)| key.eq_ignore_ascii_case("redirect_uri"));
    let Some((key, target)) = redirects.next() else {
        return false;
    };
    if key != "redirect_uri" || redirects.next().is_some() {
        return false;
    }

    let Ok(callback) = Url::parse(&target) else {
        return false;
    };
    let Some(port) = callback.port().filter(|port| *port != 0) else {
        return false;
    };
    target == format!("http://127.0.0.1:{port}/auth/callback")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ISSUER: &str = "https://auth.openai.com/oauth/authorize";
    const CALLBACK: &str = "http://127.0.0.1:41234/auth/callback";

    fn authorization(issuer: &str, redirect: &str) -> String {
        let mut url = Url::parse(issuer).unwrap();
        url.query_pairs_mut().append_pair("redirect_uri", redirect);
        url.into()
    }

    #[test]
    fn accepts_the_exact_profile_and_rejects_duplicate_or_missing_callbacks() {
        let url = authorization(ISSUER, CALLBACK);

        assert!(trusted_authorization_url(&url));
        assert!(!trusted_authorization_url(&format!(
            "{url}&redirect%5Furi=bad"
        )));
        assert!(!trusted_authorization_url(&format!(
            "{url}&REDIRECT_URI=bad"
        )));
        assert!(!trusted_authorization_url(&format!("{url}#fragment")));
        assert!(!trusted_authorization_url(ISSUER));
    }

    #[test]
    fn rejects_other_origins_and_callback_aliases() {
        for issuer in [
            "http://auth.openai.com/oauth/authorize",
            "https://auth.openai.com.example.invalid/oauth/authorize",
            "https://auth.openai.com:8443/oauth/authorize",
            "https://auth.openai.com@site.invalid/oauth/authorize",
            "https://anonymous@auth.openai.com/oauth/authorize",
            "https://auth.openai.com/redirect",
        ] {
            assert!(!trusted_authorization_url(&authorization(issuer, CALLBACK)));
        }

        for redirect in [
            "http://127.0.0.1:0/auth/callback",
            "http://127.0.0.1:70000/auth/callback",
            "http://127.0.0.1/auth/callback",
            "http://127.0.0.1:41234/auth/callback?",
            "http://127.0.0.1:41234/auth/callback#",
            "http://127.0.0.1:41234/other/../auth/callback",
            "http://127.1:41234/auth/callback",
            "http://localhost:41234/auth/callback",
            "http://anonymous@127.0.0.1:41234/auth/callback",
            "http://127.0.0.1:41234/auth/callback\n",
        ] {
            assert!(!trusted_authorization_url(&authorization(ISSUER, redirect)));
        }
    }
}
