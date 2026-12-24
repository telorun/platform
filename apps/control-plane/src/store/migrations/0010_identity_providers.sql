-- Self-registration: the identity providers people sign in through, and what an account of one keeps.

-- A provider people sign in through. `kind` is `google`, `github`, `microsoft` or `oidc`; `name` is what people
-- see and `name_key` it in lowercase, so names are unique whatever their case. `issuer` is the one entry per
-- issuer a provider holds: Google's, GitHub's, an `oidc` provider's own, and for Microsoft, whose tokens each name
-- their tenant's, the one every tenant is signed in through. `registration` is `open` or `closed`; `role`,
-- `project_ids_json` (null for every project) and `stage_ids_json` are what an account that registered may do.
-- The client secret is sealed under `keys.system`. Providers are kept in the order they were added.
CREATE TABLE identity_providers (
  id text PRIMARY KEY,
  name text NOT NULL,
  name_key text NOT NULL,
  kind text NOT NULL,
  issuer text NOT NULL,
  client_id text NOT NULL,
  client_secret_sealed bytea NOT NULL,
  registration text NOT NULL,
  role text NOT NULL,
  project_ids_json text,
  stage_ids_json text,
  created_at bigint NOT NULL,
  updated_at bigint NOT NULL
);
CREATE UNIQUE INDEX identity_providers_name ON identity_providers (name_key);
CREATE UNIQUE INDEX identity_providers_issuer ON identity_providers (issuer);

-- What registration is narrowed to, any one of a kind enough and every kind given met. `kind` is `hosted_domain`,
-- `email_domain`, `tenant` or `organization`; `value` is what the operator wrote, and `external_id` the id a tenant's
-- domain or an organization's login was resolved to, which is what is compared.
CREATE TABLE identity_provider_restrictions (
  provider_id text NOT NULL REFERENCES identity_providers (id) ON DELETE CASCADE,
  kind text NOT NULL,
  value text NOT NULL,
  external_id text,
  position bigint NOT NULL,
  PRIMARY KEY (provider_id, kind, value)
);

-- `provider_issuer` is the issuer of the provider an account was made through, the one `identity_providers` holds.
-- `facts_json` is what that provider said of the person at their last sign-in that restrictions are judged by and
-- people are shown by. `registered_at` is when a sign-in registered the account (null for any other),
-- `blocked_at` when it was blocked, `terms_version` and `terms_accepted_at` the terms it accepted, and
-- `last_used_at` its last sign-in or refresh, kept to the hour.
ALTER TABLE accounts ADD COLUMN provider_issuer text;
ALTER TABLE accounts ADD COLUMN facts_json text;
ALTER TABLE accounts ADD COLUMN registered_at bigint;
ALTER TABLE accounts ADD COLUMN blocked_at bigint;
ALTER TABLE accounts ADD COLUMN terms_version text;
ALTER TABLE accounts ADD COLUMN terms_accepted_at bigint;
ALTER TABLE accounts ADD COLUMN last_used_at bigint;
CREATE INDEX accounts_registered_use ON accounts (last_used_at) WHERE registered_at IS NOT NULL;

-- The provider a sign-in was sent to, which alone may answer it, and the version of the terms the page showed it.
ALTER TABLE oauth_requests ADD COLUMN identity_provider_id text;
ALTER TABLE oauth_requests ADD COLUMN terms_version text;

-- The sessions' tend reads them in pages by status and id.
CREATE INDEX sessions_status_id ON sessions (status, id);
