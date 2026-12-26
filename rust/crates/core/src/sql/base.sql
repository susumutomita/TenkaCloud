CREATE TABLE IF NOT EXISTS host_schema(version INTEGER NOT NULL) STRICT;
INSERT INTO host_schema SELECT 5 WHERE NOT EXISTS (SELECT 1 FROM host_schema);
CREATE TABLE IF NOT EXISTS host_events(id TEXT PRIMARY KEY, body TEXT NOT NULL) STRICT;
CREATE TABLE IF NOT EXISTS host_teams(
  id TEXT PRIMARY KEY, event_id TEXT NOT NULL REFERENCES host_events(id),
  login_hash TEXT NOT NULL UNIQUE, body TEXT NOT NULL, UNIQUE(id,event_id)
) STRICT;
CREATE TABLE IF NOT EXISTS host_jobs(
  id TEXT PRIMARY KEY, event_id TEXT NOT NULL REFERENCES host_events(id),
  team_id TEXT NOT NULL, problem_id TEXT NOT NULL, body TEXT NOT NULL,
  FOREIGN KEY(team_id,event_id) REFERENCES host_teams(id,event_id),
  UNIQUE(event_id,team_id,problem_id)
) STRICT;
CREATE TABLE IF NOT EXISTS host_coordination(
  event_id TEXT NOT NULL REFERENCES host_events(id), problem_id TEXT NOT NULL,
  body TEXT NOT NULL, PRIMARY KEY(event_id,problem_id)
) STRICT;
CREATE TABLE IF NOT EXISTS host_requests(
  team_id TEXT NOT NULL REFERENCES host_teams(id), nonce TEXT NOT NULL,
  fingerprint TEXT NOT NULL, status INTEGER NOT NULL, body TEXT NOT NULL,
  PRIMARY KEY(team_id,nonce)
) STRICT;
-- Retired self-registration records remain readable in existing backups.
CREATE TABLE IF NOT EXISTS host_registrations(
  event_id TEXT PRIMARY KEY REFERENCES host_events(id),
  enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
  invitation_hash TEXT NOT NULL CHECK(length(invitation_hash)=64),
  closes_at TEXT NOT NULL, pool TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS host_registration_claims(
  event_id TEXT NOT NULL REFERENCES host_registrations(event_id),
  receipt_hash TEXT NOT NULL CHECK(length(receipt_hash)=64),
  team_id TEXT NOT NULL, login_hash TEXT NOT NULL CHECK(length(login_hash)=64),
  claimed_at TEXT NOT NULL,
  PRIMARY KEY(event_id,receipt_hash), UNIQUE(event_id,team_id),
  FOREIGN KEY(team_id,event_id) REFERENCES host_teams(id,event_id)
) STRICT;
CREATE TABLE IF NOT EXISTS host_problem_completions(
  event_id TEXT NOT NULL, team_id TEXT NOT NULL, problem_id TEXT NOT NULL,
  completed_at TEXT NOT NULL, bonus_points INTEGER,
  FOREIGN KEY(team_id,event_id) REFERENCES host_teams(id,event_id),
  PRIMARY KEY(event_id,team_id,problem_id)
) STRICT;
CREATE TABLE IF NOT EXISTS host_notifications(
  id TEXT PRIMARY KEY, event_id TEXT NOT NULL REFERENCES host_events(id), body TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS host_uptime_state(
  event_id TEXT NOT NULL, team_id TEXT NOT NULL, problem_id TEXT NOT NULL,
  body TEXT NOT NULL, PRIMARY KEY(event_id,team_id,problem_id),
  FOREIGN KEY(team_id,event_id) REFERENCES host_teams(id,event_id)
) STRICT;
CREATE TABLE IF NOT EXISTS host_uptime_endpoints(
  event_id TEXT NOT NULL, team_id TEXT NOT NULL, problem_id TEXT NOT NULL,
  slot TEXT NOT NULL, override_url TEXT NOT NULL, updated_at TEXT NOT NULL,
  PRIMARY KEY(event_id,team_id,problem_id,slot),
  FOREIGN KEY(team_id,event_id) REFERENCES host_teams(id,event_id)
) STRICT;
CREATE TABLE IF NOT EXISTS host_uptime_observations(
  event_id TEXT NOT NULL, team_id TEXT NOT NULL, problem_id TEXT NOT NULL,
  minute INTEGER NOT NULL, body TEXT NOT NULL,
  PRIMARY KEY(event_id,team_id,problem_id,minute),
  FOREIGN KEY(team_id,event_id) REFERENCES host_teams(id,event_id)
) STRICT;
CREATE TABLE IF NOT EXISTS host_accounts(account_id TEXT PRIMARY KEY, body TEXT NOT NULL) STRICT;
CREATE TABLE IF NOT EXISTS host_agent_keys(
  team_id TEXT PRIMARY KEY REFERENCES host_teams(id), key_hash TEXT NOT NULL UNIQUE
) STRICT;
-- The primary key is what makes an AI team's instruction a single use.
CREATE TABLE IF NOT EXISTS host_division_instructions(
  team_id TEXT PRIMARY KEY REFERENCES host_teams(id),
  sent_at TEXT NOT NULL, body TEXT NOT NULL
) STRICT;
