-- Need offerings and need claims. An offering is a provisioner's environment under a name: `type_*` is what it
-- supplies, fixed at its first answer, `answered_type_*`, `version`, `features_json` and `external` are its last
-- answer, and `read_message` is why the last read failed, null once one succeeded. Whether it is available is derived.
-- A claim outlives its environment, so it references none. `need` is null while it is detached and while it is being
-- deleted. `asked_json` is the need as its provisioner is asked for it, `fields_json` the fields of the claimant's need
-- type with whether each is required, null while no version here declares the need. Its two value sets are sealed under
-- its environment's data key, and gone with it.
CREATE TABLE need_offerings (
  id text PRIMARY KEY,
  name text NOT NULL UNIQUE,
  environment_id text NOT NULL UNIQUE REFERENCES environments (id),
  allowed_project_ids_json text,
  type_module text,
  type_name text,
  answered_type_module text,
  answered_type_name text,
  version text,
  features_json text,
  external bigint,
  read_message text,
  created_at bigint NOT NULL
);
CREATE TABLE need_claims (
  id text PRIMARY KEY,
  offering_id text NOT NULL REFERENCES need_offerings (id),
  project_id text NOT NULL,
  app_id text NOT NULL,
  environment_id text NOT NULL,
  need text,
  asked_json text NOT NULL,
  fields_json text,
  state text NOT NULL,
  message text,
  generation bigint NOT NULL,
  attempt bigint NOT NULL,
  used bigint NOT NULL,
  sealed_internal bytea,
  internal_fingerprint text,
  sealed_external bytea,
  external_fingerprint text,
  detached_at bigint,
  detached_from text,
  deletes_at bigint,
  created_at bigint NOT NULL
);
CREATE UNIQUE INDEX need_claims_need ON need_claims (environment_id, need) WHERE need IS NOT NULL;
CREATE INDEX need_claims_environment ON need_claims (environment_id, id);
CREATE INDEX need_claims_offering ON need_claims (offering_id, id);
CREATE INDEX need_claims_project ON need_claims (project_id, id);
-- The offering a need is to be supplied by, in place of values: `fields_json` is then empty.
ALTER TABLE need_values ADD COLUMN offering text;
ALTER TABLE deployment_needs ADD COLUMN offering text;
-- The entry of the closure `needs_json` is of, which places the module paths it names; null beside an earlier report.
ALTER TABLE deployments ADD COLUMN entry text;
-- `values_recorded`: its values are those another deployment recorded. `need_claims_json`: by need, the claim it takes
-- its values from and the fingerprint of the set it was given. `claims_since`: when it began to wait for them.
ALTER TABLE deployments ADD COLUMN values_recorded bigint NOT NULL DEFAULT 0;
ALTER TABLE deployments ADD COLUMN need_claims_json text;
ALTER TABLE deployments ADD COLUMN claims_since bigint;
-- The values of a claim its current deployment uses changed: another deployment of it follows.
ALTER TABLE environments ADD COLUMN claims_changed bigint NOT NULL DEFAULT 0;
-- An offering this store was asked to seed, once per name: the source it is made from and the variables its environment
-- is given. `environment_id` and `deployment_id` are what the seeding made, referencing neither, since both may be
-- deleted. `asked_at` is when the source was last asked for.
CREATE TABLE seeded_offerings (
  name text PRIMARY KEY,
  source text NOT NULL,
  variables_json text NOT NULL,
  environment_id text,
  deployment_id text,
  done bigint NOT NULL,
  asked_at bigint,
  failure_told bigint NOT NULL,
  refusal_told bigint NOT NULL,
  created_at bigint NOT NULL
);
