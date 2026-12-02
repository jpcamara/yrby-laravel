use laravel::config::Section;

/// How long the demo's grants last, in seconds. An hour unless GRANT_TTL says
/// otherwise; the tests set a few seconds to watch a page renew its grant.
#[derive(Clone, Section)]
pub struct Grants {
    #[env("GRANT_TTL", default = 3600)]
    pub ttl: i64,
}

/// What the browser needs to reach Reverb. The key is public; the secret
/// never leaves the server.
#[derive(Clone, Section)]
pub struct ReverbClient {
    #[env("REVERB_APP_KEY", default = "")]
    pub key: String,
    #[env("REVERB_HOST", default = "localhost")]
    pub host: String,
    #[env("REVERB_PORT", default = 8080)]
    pub port: u16,
}
