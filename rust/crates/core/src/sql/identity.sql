CREATE TABLE IF NOT EXISTS host_organizer_users(
  id TEXT PRIMARY KEY, username TEXT NOT NULL UNIQUE, role TEXT NOT NULL,
  status TEXT NOT NULL, auth_version INTEGER NOT NULL,
  password_hash TEXT NOT NULL, created_at INTEGER NOT NULL,
  CHECK(role IN ('Admin','Operator','Viewer')),
  CHECK(status IN ('active','disabled'))
) STRICT;
CREATE TABLE IF NOT EXISTS host_organizer_identities(
  id TEXT PRIMARY KEY, provider TEXT NOT NULL,
  issuer TEXT NOT NULL, subject TEXT NOT NULL,
  user_id TEXT NOT NULL REFERENCES host_organizer_users(id) ON DELETE CASCADE,
  UNIQUE(provider,issuer,subject), UNIQUE(provider,issuer,user_id)
) STRICT;
CREATE TABLE IF NOT EXISTS host_settings(key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;
CREATE TABLE IF NOT EXISTS host_sessions(
  token_hash TEXT PRIMARY KEY, refresh_hash TEXT NOT NULL UNIQUE,
  user_id TEXT REFERENCES host_organizer_users(id) ON DELETE CASCADE,
  identity_id TEXT REFERENCES host_organizer_identities(id) ON DELETE CASCADE,
  auth_method TEXT NOT NULL, auth_version INTEGER NOT NULL,
  issued_at INTEGER NOT NULL, last_seen INTEGER NOT NULL, expires INTEGER NOT NULL,
  CHECK(auth_method IN ('host-key','saml','local-password'))
) STRICT;
