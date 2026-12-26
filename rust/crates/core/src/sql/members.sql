-- Who may use one organization of a shared service. A person is only an identifier computed from
-- what their identity provider calls them; no name, address, password or token is kept.
CREATE TABLE host_members(id TEXT PRIMARY KEY, body TEXT NOT NULL) STRICT;
CREATE TABLE host_member_sessions(
  token_hash TEXT PRIMARY KEY, member_id TEXT NOT NULL, door TEXT NOT NULL,
  team_id TEXT, started INTEGER NOT NULL, expires INTEGER NOT NULL
) STRICT;
CREATE TABLE host_invitations(id TEXT PRIMARY KEY, body TEXT NOT NULL) STRICT;
CREATE TABLE host_audit(id INTEGER PRIMARY KEY, body TEXT NOT NULL) STRICT;
