//! Where each provider type is asked. A control plane asks the providers' own hosts; only a test, through what a
//! host is opened with, asks others. No Node twin.

/// The origins of the providers that are not an issuer an operator names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderHosts {
    /// Google's issuer.
    pub google: String,
    /// Microsoft's sign-in, below which each tenant has its own.
    pub microsoft: String,
    /// GitHub's, which names its OAuth issuer and its metadata.
    pub github: String,
    /// GitHub's API.
    pub github_api: String,
}

impl Default for ProviderHosts {
    fn default() -> Self {
        Self {
            google: "https://accounts.google.com".to_owned(),
            microsoft: "https://login.microsoftonline.com".to_owned(),
            github: "https://github.com".to_owned(),
            github_api: "https://api.github.com".to_owned(),
        }
    }
}

impl ProviderHosts {
    /// The issuer GitHub's OAuth metadata names, which its accounts and trusts name.
    pub fn github_issuer(&self) -> String {
        format!("{}/login/oauth", self.github)
    }

    /// GitHub's OAuth metadata (RFC 8414).
    pub fn github_metadata(&self) -> String {
        format!("{}/.well-known/oauth-authorization-server/login/oauth", self.github)
    }

    /// The one issuer a Microsoft provider holds.
    pub fn microsoft_issuer(&self) -> String {
        format!("{}/common/v2.0", self.microsoft)
    }

    /// The keys every tenant's tokens are signed by.
    pub fn microsoft_keys(&self) -> String {
        format!("{}/common/discovery/v2.0/keys", self.microsoft)
    }

    /// What a tenant's issuer is, where the tenant is `tenant`.
    pub fn microsoft_tenant_issuer(&self, tenant: &str) -> String {
        format!("{}/{tenant}/v2.0", self.microsoft)
    }
}
