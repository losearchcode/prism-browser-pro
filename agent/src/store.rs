// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright 2026 Bogdan Shapovalov and the Fury authors

//! The local store — what one machine knows without a server.
//!
//! Solo use is the default mode (docs/01), and it has to be complete on its own:
//! projects, profiles, proxies. The schema deliberately mirrors the server's,
//! field for field where they overlap, because the two directions that matter
//! both depend on it — pushing a local project up to a team server, and pulling
//! a shared project down to work offline.
//!
//! What is *not* here is anything about people. There are no users, no
//! passwords and no permissions in local mode, because there is nobody to
//! distinguish: whoever can read this file is the owner. Asking for an email
//! and a password with no server to authenticate against would be theatre.

use std::path::Path;

use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Row, SqlitePool};

#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
    /// Seals the two columns that are secrets: a proxy password, and a rotation
    /// link that usually embeds an API key. Shared rather than owned, because
    /// the key is per machine and a second one would seal values the first
    /// could not open.
    vault: std::sync::Arc<crate::vault::Vault>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub notes: String,
    pub profile_count: i64,
}

/// A login stored beside a profile.
///
/// The password and the TOTP seed are sealed in the database and travel to the
/// UI in the clear, which is the same trade the proxy password makes: there is
/// nobody on this machine to hide them from, and an operator who cannot see
/// what they typed cannot fix it. A team server is where masking becomes a real
/// distinction, and it has `reveal_secrets` for it.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Credential {
    #[serde(default)]
    pub id: String,
    pub profile_id: String,
    pub label: String,
    #[serde(default)]
    pub site: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    /// An `otpauth://` URI once stored. Accepts a bare base32 secret on the way
    /// in; see `upsert_credential` for why it does not stay that way.
    #[serde(default)]
    pub totp: Option<String>,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Proxy {
    pub id: String,
    pub name: String,
    /// "http" | "https" | "socks5" | "wireguard". For "wireguard" the whole
    /// .conf is in `password` and host/port are its Endpoint, for display.
    pub kind: String,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    /// Present in local mode: there is nobody to hide it from, and the operator
    /// has to be able to check what they typed. A team server masks this for
    /// anyone without `reveal_secrets`; that distinction only exists there.
    pub password: Option<String>,
    pub last_country: Option<String>,
    pub last_ip: Option<String>,
    /// The timezone of the exit, as the checker reported it.
    ///
    /// This is what a profile with no timezone of its own follows. A browser
    /// claiming Europe/Berlin while its traffic leaves in Amsterdam is one
    /// subtraction away from being noticed, and it is the cheapest check a
    /// detector runs.
    #[serde(default)]
    pub last_timezone: Option<String>,
    /// Where the exit says it is, as "lat,lng". The same lookup that answers
    /// with a timezone answers with this; a profile whose clock follows Berlin
    /// while its geolocation follows the host is the contradiction the timezone
    /// work existed to remove, one field over.
    pub last_location: Option<String>,
    /// A URL that makes the provider hand out a new exit IP.
    ///
    /// Mobile and rotating residential proxies are sold this way, and an
    /// operator who has to leave the app to curl a link will forget to. Stored
    /// with the proxy because it usually embeds an API key — which is also why
    /// a team server will have to encrypt it rather than show it around.
    #[serde(default)]
    pub rotate_url: Option<String>,
    /// Where to ask what the exit looks like. `None` uses the default.
    #[serde(default)]
    pub checker_url: Option<String>,
}

impl Proxy {
    /// The upstream URL the relay takes.
    pub fn url(&self) -> String {
        // A WireGuard proxy keeps its whole config where a password goes —
        // sealed like one here and on a team server — and the URL carries it
        // the same way (`wireguard::url`).
        if self.kind == "wireguard" {
            return crate::wireguard::url(self.password.as_deref().unwrap_or(""), &self.host, self.port);
        }
        match (&self.username, &self.password) {
            (Some(u), Some(p)) => format!("{}://{u}:{p}@{}:{}", self.kind, self.host, self.port),
            _ => format!("{}://{}:{}", self.kind, self.host, self.port),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InlineList {
    pub name: String,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    /// `None` when the profile is in no project. The Profiles list is the
    /// master list — every profile, whatever it is filed under — and a project
    /// is a grouping the profile can be put into or taken out of.
    pub project_id: Option<String>,
    /// Filled in by the listing so the flat view can show where a profile is
    /// filed without a second request per row. Not stored.
    #[serde(default)]
    pub project_name: Option<String>,
    pub name: String,
    pub notes: String,
    pub tags: Vec<String>,
    /// The account's own stage — "warming", "banned", whatever the operator
    /// calls it. Free text; empty is none. Distinct from tags (membership) and
    /// from the lock (who has it open). docs/16 5.5.
    #[serde(default)]
    pub status: String,
    /// Names of blocklists the relay refuses connections against. Empty for a
    /// profile that blocks nothing, which is the default and costs one
    /// `is_empty` per connection. See `blocklist.rs`.
    #[serde(default)]
    pub blocklists: Vec<String>,
    /// Lists that arrive with the profile rather than by name: the
    /// organisation's, attached to the caller's grant and folded into the
    /// launch spec by the server (docs/16, 5.19). Never stored here — a team
    /// profile's record lives on the server — and applied on top of
    /// `blocklists` at launch with the same parser.
    #[serde(default)]
    pub inline_lists: Vec<InlineList>,
    pub persona_id: String,
    pub fp_seed: i64,
    /// The proxy in full, for a caller that is READING a profile: the list
    /// wants a name and a country to show without a second request per row.
    ///
    /// Optional on the way in, and that is the whole point of the field below.
    /// Writing a profile never used anything here but the id — see
    /// `upsert_profile` — while serde required the entire struct, so a client
    /// that sent `{"proxy": {"id": "..."}}` was refused with `missing field
    /// \`name\``. Which is exactly what the desktop dialog sent, so creating a
    /// profile with a proxy from it had never once worked. The error named a
    /// field the caller had never heard of, on a form where the visible name
    /// box was filled in.
    /// May this profile open with no proxy at all?
    ///
    /// Off for every profile that does not say otherwise, and the refusal it
    /// lifts is the oldest rule here: everything a profile does goes out
    /// through its proxy, and without one it goes out through this machine.
    /// That is the right default and it stays the default.
    ///
    /// A per-profile flag rather than a setting, because it is a property of
    /// the work: a throwaway profile for reading documentation and a warmed
    /// account are not the same thing and must not share a switch. A team
    /// profile cannot set it at all — the server refuses a profile with no
    /// proxy outright, because that one opens on somebody else's machine and
    /// "this machine" would be theirs.
    #[serde(default)]
    pub allow_no_proxy: bool,
    #[serde(default)]
    pub proxy: Option<Proxy>,
    /// What a caller WRITING a profile supplies: which proxy, and nothing else.
    ///
    /// Takes precedence over `proxy` above. A profile that carried a whole
    /// proxy on the way in could also rewrite that proxy's host and password as
    /// a side effect of being saved, which is not a thing saving a profile
    /// should be able to do.
    #[serde(default)]
    pub proxy_id: Option<String>,
    /// `None` means "follow the proxy's exit": resolved at every launch in
    /// `ipc.rs` (timezone, languages and position, from one lookup), never
    /// written back here, so a proxy that moves moves the profile with it.
    pub timezone: Option<String>,
    pub languages: Option<Vec<String>>,
    /// Machine fields pinned by hand over the persona. Empty for almost every
    /// profile, and applied — and re-validated — at every launch, never baked
    /// into the persona id.
    #[serde(default)]
    pub overrides: fury_shared::overrides::MachineOverrides,
    /// Selected browser engine kernel ID (e.g. "fury-chromium-158", "camoufox-159").
    #[serde(default)]
    pub kernel_id: Option<String>,
    pub start_urls: Vec<String>,
    pub last_opened_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionRow {
    pub id: String,
    pub name: String,
    pub url: String,
    pub format: String,
    pub auto_update_minutes: i64,
    pub upload_bytes: i64,
    pub download_bytes: i64,
    pub total_bytes: i64,
    pub expire_timestamp: i64,
    pub last_sync_at: Option<String>,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionNodeRow {
    pub id: String,
    pub subscription_id: Option<String>,
    pub node_uid: String,
    pub name: String,
    pub protocol: String,
    pub server: String,
    pub port: u16,
    pub outbound_json: String,
    pub country_code: Option<String>,
    pub exit_ip: Option<String>,
    pub timezone: Option<String>,
    pub latency_ms: Option<i64>,
    pub udp_supported: bool,
    pub status: String,
    pub is_orphaned: bool,
    pub last_checked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileGatewayBindingRow {
    pub profile_id: String,
    pub mode: String, // "direct_node" | "chain" | "legacy"
    pub primary_node_id: Option<String>,
    pub landing_node_id: Option<String>,
    pub landing_proxy_id: Option<String>,
    pub routing_policy: String, // "strict_global" | "bypass_cn" | "custom_bypass"
    pub bypass_domains: Vec<String>,
    pub expected_ip: Option<String>,
    pub expected_country: Option<String>,
    pub strict_unique_ip: bool,
    pub check_ip_change: bool,
    pub check_country_change: bool,
    pub auto_trip_on_drift: bool,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileLaunchGuardRow {
    pub profile_id: String,
    pub last_exit_ip: Option<String>,
    pub last_exit_country: Option<String>,
    pub last_exit_timezone: Option<String>,
    pub last_kernel_id: Option<String>,
    pub last_proxy_fingerprint: Option<String>,
    pub last_fingerprint_hash: Option<String>,
    pub last_fingerprint_summary_json: Option<String>,
    pub locked: bool,
    pub lock_reason: Option<String>,
    pub anomalies_json: Option<String>,
    pub locked_at: Option<String>,
    pub unlocked_at: Option<String>,
    pub last_launch_at: Option<String>,
    pub updated_at: String,
}

impl Store {
    pub async fn open(path: &Path) -> anyhow::Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
            // Off by default in SQLite, and the profiles→proxies ON DELETE SET
            // NULL is load-bearing: without this it silently does nothing.
            .foreign_keys(true);

        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await?;

        // The file holds proxy credentials and, next to it, cookie jars for live
        // accounts. Nothing else on the machine has any business reading it.
        //
        // Best effort on both platforms — an unwritable ACL is not a reason to
        // refuse to start — but it is ATTEMPTED on both, which a `#[cfg(unix)]`
        // here would not have been.
        let _ = fury_platform::perms::owner_only_file(path);

        let store = Self {
            pool,
            vault: std::sync::Arc::new(crate::vault::Vault::open()),
        };
        store.migrate().await?;
        Ok(store)
    }

    /// A store whose vault key is a constant, so tests exercise sealing without
    /// asking the machine's keychain for anything — no permission dialog in the
    /// middle of `cargo test`, and nothing left behind on the machine that ran
    /// it.
    #[cfg(test)]
    pub async fn open_for_tests(path: &std::path::Path) -> anyhow::Result<Self> {
        let store = Self::open(path).await?;
        Ok(Self {
            pool: store.pool.clone(),
            vault: std::sync::Arc::new(crate::vault::Vault::for_tests([42u8; 32])),
        })
    }

    async fn migrate(&self) -> anyhow::Result<()> {
        sqlx::raw_sql(
            r#"
            CREATE TABLE IF NOT EXISTS projects (
                id          TEXT PRIMARY KEY,
                name        TEXT NOT NULL,
                notes       TEXT NOT NULL DEFAULT '',
                created_at  TEXT NOT NULL,
                deleted_at  TEXT
            );

            CREATE TABLE IF NOT EXISTS proxies (
                id            TEXT PRIMARY KEY,
                name          TEXT NOT NULL,
                kind          TEXT NOT NULL,
                host          TEXT NOT NULL,
                port          INTEGER NOT NULL,
                username      TEXT,
                password      TEXT,
                rotate_url    TEXT,
                checker_url   TEXT,
                last_ip       TEXT,
                last_country  TEXT,
                checked_at    TEXT,
                created_at    TEXT NOT NULL,
                deleted_at    TEXT
            );

            CREATE TABLE IF NOT EXISTS profiles (
                id             TEXT PRIMARY KEY,
                -- Nullable, and SET NULL rather than CASCADE. A project is a
                -- way of grouping profiles, not the thing that owns them: the
                -- profile is the asset, and deleting a folder must never be a
                -- way to lose a warmed account. NULL means "not in a project",
                -- which the Profiles list shows like any other.
                project_id     TEXT REFERENCES projects(id) ON DELETE SET NULL,
                name           TEXT NOT NULL,
                notes          TEXT NOT NULL DEFAULT '',
                tags           TEXT NOT NULL DEFAULT '[]',
                persona_id     TEXT NOT NULL,
                fp_seed        INTEGER NOT NULL,
                -- SET NULL rather than CASCADE: deleting a proxy must not delete
                -- the profiles that used it. A warmed account is worth more than
                -- the exit it happened to go out through.
                proxy_id       TEXT REFERENCES proxies(id) ON DELETE SET NULL,
                timezone       TEXT,
                languages      TEXT,
                start_urls     TEXT NOT NULL DEFAULT '[]',
                last_opened_at TEXT,
                created_at     TEXT NOT NULL,
                -- Soft delete: a profile holding a warmed account must not be
                -- lost to a stray click (docs/12).
                deleted_at     TEXT
            );

            CREATE INDEX IF NOT EXISTS profiles_by_project ON profiles(project_id);

            -- What a shared account needs besides the browser: the login, and
            -- the two-factor seed that goes with it.
            --
            -- Sealed with the machine key, like a proxy password, and for the
            -- same reason: this file sits beside the profile directories and is
            -- backed up with them. A seed in the clear here is a seed in every
            -- backup, forever.
            --
            -- One row per login rather than one per profile, because an account
            -- often has a second one — a mail login for the recovery address,
            -- a separate seed for the admin panel — and the alternative is
            -- operators putting all of it in `notes`.
            CREATE TABLE IF NOT EXISTS credentials (
                id          TEXT PRIMARY KEY,
                profile_id  TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
                label       TEXT NOT NULL,
                site        TEXT NOT NULL DEFAULT '',
                username    TEXT,
                -- Sealed. NULL means "not stored", which is different from an
                -- empty password and has to stay different.
                password    TEXT,
                -- Sealed. The base32 seed, or the whole otpauth:// URI — both
                -- are accepted on the way in and normalised to a URI so the
                -- digits, period and hash travel with it.
                totp        TEXT,
                notes       TEXT NOT NULL DEFAULT '',
                created_at  TEXT NOT NULL,
                updated_at  TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS credentials_by_profile ON credentials(profile_id);

            CREATE TABLE IF NOT EXISTS subscriptions (
                id                  TEXT PRIMARY KEY,
                name                TEXT NOT NULL,
                url                 TEXT NOT NULL,
                format              TEXT NOT NULL DEFAULT 'auto',
                auto_update_minutes INTEGER NOT NULL DEFAULT 0,
                upload_bytes        INTEGER NOT NULL DEFAULT 0,
                download_bytes      INTEGER NOT NULL DEFAULT 0,
                total_bytes         INTEGER NOT NULL DEFAULT 0,
                expire_timestamp    INTEGER NOT NULL DEFAULT 0,
                last_sync_at        TEXT,
                last_error          TEXT,
                created_at          TEXT NOT NULL,
                updated_at          TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS subscription_nodes (
                id              TEXT PRIMARY KEY,
                subscription_id TEXT,
                node_uid        TEXT NOT NULL,
                name            TEXT NOT NULL,
                protocol        TEXT NOT NULL,
                server          TEXT NOT NULL,
                port            INTEGER NOT NULL,
                outbound_json   TEXT NOT NULL,
                country_code    TEXT,
                exit_ip         TEXT,
                timezone        TEXT,
                latency_ms      INTEGER,
                udp_supported   INTEGER NOT NULL DEFAULT 0,
                status          TEXT NOT NULL DEFAULT 'active',
                is_orphaned     INTEGER NOT NULL DEFAULT 0,
                last_checked_at TEXT,
                created_at      TEXT NOT NULL,
                updated_at      TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_sub_nodes_sub ON subscription_nodes(subscription_id);

            CREATE TABLE IF NOT EXISTS profile_gateway_bindings (
                profile_id           TEXT PRIMARY KEY REFERENCES profiles(id) ON DELETE CASCADE,
                mode                 TEXT NOT NULL DEFAULT 'direct_node',
                primary_node_id      TEXT,
                landing_node_id      TEXT,
                landing_proxy_id     TEXT,
                routing_policy       TEXT NOT NULL DEFAULT 'strict_global',
                bypass_domains_json  TEXT NOT NULL DEFAULT '[]',
                expected_ip          TEXT,
                expected_country     TEXT,
                strict_unique_ip     INTEGER NOT NULL DEFAULT 0,
                check_ip_change      INTEGER NOT NULL DEFAULT 1,
                check_country_change INTEGER NOT NULL DEFAULT 1,
                auto_trip_on_drift   INTEGER NOT NULL DEFAULT 1,
                updated_at           TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS profile_launch_guards (
                profile_id                    TEXT PRIMARY KEY REFERENCES profiles(id) ON DELETE CASCADE,
                last_exit_ip                  TEXT,
                last_exit_country             TEXT,
                last_exit_timezone            TEXT,
                last_kernel_id                TEXT,
                last_proxy_fingerprint        TEXT,
                last_fingerprint_hash         TEXT,
                last_fingerprint_summary_json TEXT,
                locked                        INTEGER NOT NULL DEFAULT 0,
                lock_reason                   TEXT,
                anomalies_json                TEXT NOT NULL DEFAULT '[]',
                locked_at                     TEXT,
                unlocked_at                   TEXT,
                last_launch_at                TEXT,
                updated_at                    TEXT NOT NULL
            );

            -- Added after the first release of the schema. SQLite has no
            -- IF NOT EXISTS for columns, so these run through a separate path
            -- below; see add_column().
            "#,
        )
        .execute(&self.pool)
        .await?;

        // Columns added after the first schema shipped. SQLite cannot express
        // "add if absent", and a failed ADD COLUMN on an existing column is the
        // expected case rather than an error worth surfacing.
        //
        // `group_name` was one of these and is gone. The column is deliberately
        // *not* dropped from databases that already have it: removing a column
        // in SQLite means rebuilding the table, and rebuilding a table that
        // holds warmed accounts to reclaim a few unused bytes is a bad trade.
        for stmt in [
            "ALTER TABLE proxies ADD COLUMN rotate_url TEXT",
            "ALTER TABLE proxies ADD COLUMN checker_url TEXT",
            "ALTER TABLE proxies ADD COLUMN last_timezone TEXT",
            // "lat,lng" exactly as the checker reports it. Stored as text rather
            // than two reals because it is only ever handed on whole, and a pair
            // of columns invites one of them being set without the other.
            "ALTER TABLE proxies ADD COLUMN last_location TEXT",
            // Which blocklists this profile refuses connections to. Names, not
            // contents: a list is a hundred thousand domains and belongs in a
            // file that several profiles share, not copied into every row.
            "ALTER TABLE profiles ADD COLUMN blocklists TEXT NOT NULL DEFAULT '[]'",
            // The account's stage, beside the lock's state. See Profile.status.
            "ALTER TABLE profiles ADD COLUMN status TEXT NOT NULL DEFAULT ''",
            // Permission to open with no proxy, per profile. Defaulting to 0
            // is the whole point: every profile that existed before this
            // column keeps the old refusal, and nothing changes for anybody
            // who does not go and tick it.
            "ALTER TABLE profiles ADD COLUMN allow_no_proxy INTEGER NOT NULL DEFAULT 0",
            // Machine fields set by hand, as one JSON object. '{}' is "as the
            // persona has it", which is every profile made before this.
            "ALTER TABLE profiles ADD COLUMN overrides TEXT NOT NULL DEFAULT '{}'",
            // Browser engine kernel ID (e.g. fury-chromium-158, camoufox-159).
            "ALTER TABLE profiles ADD COLUMN kernel_id TEXT NOT NULL DEFAULT 'fury-chromium-158'",
        ] {
            let _ = sqlx::query(stmt).execute(&self.pool).await;
        }

        self.allow_profiles_without_a_project().await?;
        Ok(())
    }

    /// Relax `profiles.project_id` to nullable on databases that predate it.
    ///
    /// SQLite cannot alter a column constraint, so this is the documented
    /// twelve-step rebuild — and it is worth the risk exactly once, because the
    /// alternative is that deleting a project keeps taking its profiles with
    /// it. Columns are named explicitly: a database from before the groups
    /// removal still carries `group_name`, and `INSERT INTO ... SELECT *` would
    /// line the columns up wrongly and quietly move data between fields.
    ///
    /// Idempotent — it inspects the existing schema and returns immediately
    /// once the column is already nullable, which is every start after the
    /// first.
    async fn allow_profiles_without_a_project(&self) -> anyhow::Result<()> {
        let notnull: Option<i64> = sqlx::query_scalar(
            "SELECT \"notnull\" FROM pragma_table_info('profiles') WHERE name = 'project_id'",
        )
        .fetch_optional(&self.pool)
        .await?;
        if notnull != Some(1) {
            return Ok(());
        }

        tracing::info!("migrating: a profile may now live outside a project");
        // Foreign keys off for the swap, and the whole thing in one
        // transaction: a database left holding profiles_new and no profiles is
        // an application that will not start again.
        sqlx::raw_sql("PRAGMA foreign_keys = OFF").execute(&self.pool).await?;
        let result = sqlx::raw_sql(
            r#"
            BEGIN;
            CREATE TABLE profiles_new (
                id             TEXT PRIMARY KEY,
                project_id     TEXT REFERENCES projects(id) ON DELETE SET NULL,
                name           TEXT NOT NULL,
                notes          TEXT NOT NULL DEFAULT '',
                tags           TEXT NOT NULL DEFAULT '[]',
                persona_id     TEXT NOT NULL,
                fp_seed        INTEGER NOT NULL,
                proxy_id       TEXT REFERENCES proxies(id) ON DELETE SET NULL,
                timezone       TEXT,
                languages      TEXT,
                start_urls     TEXT NOT NULL DEFAULT '[]',
                last_opened_at TEXT,
                created_at     TEXT NOT NULL,
                deleted_at     TEXT
            );
            INSERT INTO profiles_new
                (id, project_id, name, notes, tags, persona_id, fp_seed, proxy_id,
                 timezone, languages, start_urls, last_opened_at, created_at, deleted_at)
            SELECT
                 id, project_id, name, notes, tags, persona_id, fp_seed, proxy_id,
                 timezone, languages, start_urls, last_opened_at, created_at, deleted_at
            FROM profiles;
            DROP TABLE profiles;
            ALTER TABLE profiles_new RENAME TO profiles;
            CREATE INDEX IF NOT EXISTS profiles_by_project ON profiles(project_id);
            COMMIT;
            "#,
        )
        .execute(&self.pool)
        .await;
        sqlx::raw_sql("PRAGMA foreign_keys = ON").execute(&self.pool).await?;
        result?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // projects
    // -----------------------------------------------------------------------

    pub async fn projects(&self) -> anyhow::Result<Vec<Project>> {
        let rows = sqlx::query(
            "SELECT p.id, p.name, p.notes,
                    (SELECT count(*) FROM profiles f
                      WHERE f.project_id = p.id AND f.deleted_at IS NULL) AS n
             FROM projects p WHERE p.deleted_at IS NULL ORDER BY p.name",
        )
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| Project {
                id: r.get("id"),
                name: r.get("name"),
                notes: r.get("notes"),
                profile_count: r.get("n"),
            })
            .collect())
    }

    pub async fn create_project(&self, name: &str, notes: &str) -> anyhow::Result<String> {
        let id = new_id();
        sqlx::query("INSERT INTO projects (id, name, notes, created_at) VALUES (?, ?, ?, ?)")
            .bind(&id)
            .bind(name)
            .bind(notes)
            .bind(now())
            .execute(&self.pool)
            .await?;
        Ok(id)
    }

    pub async fn rename_project(&self, id: &str, name: &str, notes: &str) -> anyhow::Result<()> {
        sqlx::query("UPDATE projects SET name = ?, notes = ? WHERE id = ?")
            .bind(name)
            .bind(notes)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Hide a project. Its profiles stay.
    ///
    /// This deleted them too, once, and that was wrong in the way that only
    /// becomes obvious when you say it out loud: a project is a folder, and
    /// deleting a folder is not a reason to destroy what was filed in it. The
    /// profile is the asset — months of a warmed account — and it survives
    /// every organisational decision made about it. They become profiles in no
    /// project, which the Profiles list shows exactly like the rest.
    pub async fn delete_project(&self, id: &str) -> anyhow::Result<u64> {
        let mut tx = self.pool.begin().await?;
        let detached = sqlx::query(
            "UPDATE profiles SET project_id = NULL WHERE project_id = ? AND deleted_at IS NULL",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        sqlx::query("UPDATE projects SET deleted_at = ? WHERE id = ?")
            .bind(now())
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(detached)
    }

    /// How many profiles a project would take with it.
    ///
    /// Asked before the confirmation is shown, so the dialog can name the
    /// number instead of saying "and its profiles" — the difference between a
    /// warning someone reads and one they click through.
    pub async fn project_profile_count(&self, id: &str) -> anyhow::Result<i64> {
        Ok(sqlx::query_scalar(
            "SELECT count(*) FROM profiles WHERE project_id = ? AND deleted_at IS NULL",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?)
    }

    /// The project a fresh installation starts in, created on demand.
    ///
    /// Without it the first run would open on an empty sidebar and a "create a
    /// project" step that answers a question nobody asked — someone launching an
    /// anti-detect browser wants a profile, not a folder.
    pub async fn default_project(&self) -> anyhow::Result<String> {
        let existing: Option<String> = sqlx::query_scalar(
            "SELECT id FROM projects WHERE deleted_at IS NULL ORDER BY created_at LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await?;

        match existing {
            Some(id) => Ok(id),
            None => self.create_project("My profiles", "").await,
        }
    }

    // -----------------------------------------------------------------------
    // proxies
    // -----------------------------------------------------------------------

    pub async fn proxies(&self) -> anyhow::Result<Vec<Proxy>> {
        let rows = sqlx::query(
            "SELECT id, name, kind, host, port, username, password, last_country, last_ip,
                    last_timezone,
                    rotate_url, checker_url
             FROM proxies WHERE deleted_at IS NULL ORDER BY name",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(|r| self.open_proxy(row_to_proxy(r))).collect())
    }

    /// One saved proxy, opened only for an action that needs its credential.
    pub async fn proxy(&self, id: &str) -> anyhow::Result<Option<Proxy>> {
        let row = sqlx::query(
            "SELECT id, name, kind, host, port, username, password, last_country, last_ip, \
                    last_timezone, rotate_url, checker_url \
             FROM proxies WHERE id = ? AND deleted_at IS NULL",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.as_ref().map(|row| self.open_proxy(row_to_proxy(row))))
    }

    pub async fn rotating_proxy_ids(&self) -> anyhow::Result<std::collections::HashSet<String>> {
        Ok(sqlx::query_scalar(
            "SELECT id FROM proxies WHERE deleted_at IS NULL AND rotate_url IS NOT NULL AND rotate_url != ''",
        )
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .collect())
    }

    pub async fn upsert_proxy(&self, p: &Proxy) -> anyhow::Result<String> {
        let id = if p.id.is_empty() { new_id() } else { p.id.clone() };
        // A secret this machine cannot open right now was shown to the form as
        // blank, and the form sends the blank back. Writing it would turn "the
        // keychain refused once" into "the password is gone": a tester re-typed
        // every proxy password after an update (15.10.2026). Kept as stored
        // unless something new was typed in its place.
        let stored: Option<(Option<String>, Option<String>)> = if p.id.is_empty() {
            None
        } else {
            sqlx::query_as("SELECT password, rotate_url FROM proxies WHERE id = ?")
                .bind(&id)
                .fetch_optional(&self.pool)
                .await?
        };
        let (old_password, old_rotate) = stored.unwrap_or((None, None));
        let secret = |incoming: Option<&str>, old: Option<String>| -> Option<String> {
            match (incoming.filter(|v| !v.is_empty()), old) {
                (None, Some(old)) if !self.vault.opens(&old) => {
                    tracing::warn!(proxy = %p.name, "kept a stored secret this machine cannot open; nothing new was typed");
                    Some(old)
                }
                // Sealed on the way in. A value already stored as plaintext by
                // an older build is rewritten sealed the first time its proxy
                // is saved -- which is why there is no migration step to fail
                // on someone's laptop.
                _ => incoming.map(|v| self.vault.seal(v)),
            }
        };
        let password = secret(p.password.as_deref(), old_password);
        let rotate_url = secret(p.rotate_url.as_deref(), old_rotate);
        sqlx::query(
            "INSERT INTO proxies
                (id, name, kind, host, port, username, password, rotate_url, checker_url, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name, kind = excluded.kind, host = excluded.host,
                port = excluded.port, username = excluded.username,
                password = excluded.password, rotate_url = excluded.rotate_url,
                checker_url = excluded.checker_url, deleted_at = NULL",
        )
        .bind(&id)
        .bind(&p.name)
        .bind(&p.kind)
        .bind(&p.host)
        .bind(p.port as i64)
        .bind(&p.username)
        .bind(password)
        .bind(rotate_url)
        .bind(&p.checker_url)
        .bind(now())
        .execute(&self.pool)
        .await?;
        Ok(id)
    }

    // -----------------------------------------------------------------------
    // Credentials
    // -----------------------------------------------------------------------

    pub async fn credentials(&self, profile_id: &str) -> anyhow::Result<Vec<Credential>> {
        let rows: Vec<Credential> = sqlx::query_as(
            "SELECT id, profile_id, label, site, username, password, totp, notes
             FROM credentials WHERE profile_id = ? ORDER BY label",
        )
        .bind(profile_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|c| self.open_credential(c)).collect())
    }

    pub async fn upsert_credential(&self, c: &Credential) -> anyhow::Result<String> {
        let id = if c.id.is_empty() { new_id() } else { c.id.clone() };

        // Normalised on the way in, not on the way out. A seed pasted as a bare
        // base32 string carries no digits, period or hash, and storing it as
        // pasted means guessing them at every read; storing the URI means the
        // parameters travel with the secret and a seed that came from a
        // SHA-256 issuer keeps saying so.
        //
        // It also refuses here, in front of the person who pasted it, rather
        // than at the moment they need a code to log in.
        let totp = match c.totp.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
            Some(raw) => Some(fury_shared::totp::Totp::parse(raw)?.to_uri()),
            None => None,
        };

        sqlx::query(
            "INSERT INTO credentials
                (id, profile_id, label, site, username, password, totp, notes, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET
                label = excluded.label, site = excluded.site,
                username = excluded.username, password = excluded.password,
                totp = excluded.totp, notes = excluded.notes,
                updated_at = excluded.updated_at",
        )
        .bind(&id)
        .bind(&c.profile_id)
        .bind(&c.label)
        .bind(&c.site)
        .bind(&c.username)
        .bind(c.password.as_deref().filter(|v| !v.is_empty()).map(|v| self.vault.seal(v)))
        .bind(totp.as_deref().map(|v| self.vault.seal(v)))
        .bind(&c.notes)
        .bind(now())
        .bind(now())
        .execute(&self.pool)
        .await?;
        Ok(id)
    }

    pub async fn delete_credential(&self, id: &str) -> anyhow::Result<()> {
        // Hard delete, unlike a profile. A login somebody removed is a login
        // they meant to remove, and a soft-deleted password is a password still
        // in the file.
        sqlx::query("DELETE FROM credentials WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    fn open_credential(&self, mut c: Credential) -> Credential {
        c.password = c.password.map(|v| self.vault.open_value(&v));
        c.totp = c.totp.map(|v| self.vault.open_value(&v));
        c
    }

    /// Unseal the two secret columns.
    fn open_proxy(&self, mut p: Proxy) -> Proxy {
        p.password = p.password.map(|v| self.vault.open_value(&v));
        p.rotate_url = p.rotate_url.map(|v| self.vault.open_value(&v));
        p
    }

    /// Remember what a proxy's exit looked like.
    ///
    /// Stored so a launch does not have to ask the network what timezone to
    /// claim every single time. A profile that follows its exit needs the
    /// answer before the browser starts, and a round trip in front of every
    /// launch is a round trip an operator waits through fifty times a day.
    pub async fn record_exit(
        &self,
        proxy_id: &str,
        ip: Option<&str>,
        country: Option<&str>,
        timezone: Option<&str>,
        location: Option<&str>,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "UPDATE proxies SET last_ip = ?, last_country = ?, last_timezone = ?, \
                    last_location = ?, checked_at = ? WHERE id = ?",
        )
        .bind(ip)
        .bind(country)
        .bind(timezone)
        .bind(location)
        .bind(now())
        .bind(proxy_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The machine key, shared rather than rebuilt: a second vault would seal
    /// values the first could not open.
    pub fn vault(&self) -> &crate::vault::Vault {
        &self.vault
    }

    /// The vault itself, for the one caller that outlives the borrow: priming
    /// the key hands it to a thread.
    pub fn vault_handle(&self) -> &std::sync::Arc<crate::vault::Vault> {
        &self.vault
    }

    /// Whether secrets are actually being sealed, for the interface to report.
    pub fn vault_available(&self) -> bool {
        self.vault.available()
    }

    /// Saved proxies whose password or rotation link this machine cannot open
    /// now: they read back blank, and a launch through one sends no password.
    /// Said on screen, with a way to ask the keychain again.
    pub async fn unreadable_proxies(&self) -> anyhow::Result<Vec<String>> {
        let rows: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT name, password, rotate_url FROM proxies WHERE deleted_at IS NULL ORDER BY name",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter(|(_, pw, rot)| [pw, rot].into_iter().flatten().any(|v| !self.vault.opens(v)))
            .map(|(name, _, _)| name)
            .collect())
    }

    pub async fn delete_proxy(&self, id: &str) -> anyhow::Result<()> {
        sqlx::query("UPDATE proxies SET deleted_at = ? WHERE id = ?")
            .bind(now())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // profiles
    // -----------------------------------------------------------------------

    /// Every profile, or one project's.
    ///
    /// `None` is the Profiles view and the default one: the flat list of
    /// everything on this machine, which is what an operator actually works
    /// from. Filtering by project is a narrowing of it, not the other way
    /// round.
    pub async fn profiles(&self, project_id: Option<&str>) -> anyhow::Result<Vec<Profile>> {
        let rows = sqlx::query(
            "SELECT f.id, f.project_id, f.name, f.notes, f.tags, f.blocklists, f.status, f.persona_id, f.fp_seed,
                    f.timezone, f.languages, f.overrides, f.kernel_id, f.start_urls, f.allow_no_proxy, f.last_opened_at,
                    p.name AS project_name,
                    x.id AS px_id, x.name AS px_name, x.kind AS px_kind, x.host AS px_host,
                    x.port AS px_port, x.username AS px_user, x.password AS px_pass,
                    x.last_country AS px_country, x.last_ip AS px_ip,
                    x.last_timezone AS px_tz, x.last_location AS px_loc
             FROM profiles f
             LEFT JOIN projects p ON p.id = f.project_id AND p.deleted_at IS NULL
             LEFT JOIN proxies x ON x.id = f.proxy_id AND x.deleted_at IS NULL
             WHERE (?1 IS NULL OR f.project_id = ?1) AND f.deleted_at IS NULL
             ORDER BY f.name",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;

        Ok(rows.into_iter().map(row_to_profile).collect())
    }

    /// Put profiles into a project, or take them out of one with `None`.
    ///
    /// Bulk, because the operation an operator actually performs is "these six
    /// go to the German shop", never one at a time.
    pub async fn move_profiles(
        &self,
        ids: &[String],
        project_id: Option<&str>,
    ) -> anyhow::Result<u64> {
        let mut moved = 0;
        let mut tx = self.pool.begin().await?;
        for id in ids {
            moved += sqlx::query(
                "UPDATE profiles SET project_id = ? WHERE id = ? AND deleted_at IS NULL",
            )
            .bind(project_id)
            .bind(id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        }
        tx.commit().await?;
        Ok(moved)
    }

    /// One profile, with its proxy password.
    ///
    /// This is the launch path, and it is the reason this is not just a filter
    /// over `profiles()`. That listing deliberately blanks the password — a
    /// secret that is never decrypted cannot leak through a list view — and
    /// routing the launch through it meant the relay was handed a proxy with no
    /// credentials. `Proxy::url()` then produced `socks5://host:port`, the
    /// upstream answered 407, and every authenticated proxy simply did not
    /// work. Which is most of the market.
    ///
    /// So the two paths are separate on purpose: the list shows, this one acts.
    pub async fn profile(&self, id: &str) -> anyhow::Result<Option<Profile>> {
        let row = sqlx::query(
            "SELECT f.id, f.project_id, f.name, f.notes, f.tags, f.blocklists, f.status, f.persona_id, f.fp_seed,
                    f.timezone, f.languages, f.overrides, f.kernel_id, f.start_urls, f.allow_no_proxy, f.last_opened_at,
                    p.name AS project_name,
                    x.id AS px_id, x.name AS px_name, x.kind AS px_kind, x.host AS px_host,
                    x.port AS px_port, x.username AS px_user, x.password AS px_pass,
                    x.last_country AS px_country, x.last_ip AS px_ip,
                    x.last_timezone AS px_tz, x.last_location AS px_loc
             FROM profiles f
             LEFT JOIN projects p ON p.id = f.project_id AND p.deleted_at IS NULL
             LEFT JOIN proxies x ON x.id = f.proxy_id AND x.deleted_at IS NULL
             WHERE f.id = ? AND f.deleted_at IS NULL",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|r| {
            let sealed: Option<String> = r.get("px_pass");
            let mut profile = row_to_profile(r);
            if let Some(proxy) = profile.proxy.as_mut() {
                proxy.password = sealed.map(|v| self.vault.open_value(&v));
            }
            profile
        }))
    }

    /// Insert or update. `fp_seed` is only assigned on creation — changing it
    /// would silently give an existing profile a different fingerprint, which is
    /// the one thing a warmed account must never do.
    #[allow(clippy::needless_lifetimes)]
    pub async fn upsert_profile(&self, p: &Profile) -> anyhow::Result<String> {
        let id = if p.id.is_empty() { new_id() } else { p.id.clone() };
        let seed = if p.fp_seed == 0 { random_seed() } else { p.fp_seed };
        let kernel_id = p
            .kernel_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(crate::kernels::DEFAULT_KERNEL_ID);
        sqlx::query(
            "INSERT INTO profiles
                (id, project_id, name, notes, tags, blocklists, persona_id, fp_seed, proxy_id,
                 timezone, languages, start_urls, created_at, status, allow_no_proxy, overrides, kernel_id)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET
                project_id = excluded.project_id, name = excluded.name,
                notes = excluded.notes, tags = excluded.tags,
                blocklists = excluded.blocklists, status = excluded.status,
                persona_id = excluded.persona_id, proxy_id = excluded.proxy_id,
                timezone = excluded.timezone, languages = excluded.languages,
                start_urls = excluded.start_urls, allow_no_proxy = excluded.allow_no_proxy,
                overrides = excluded.overrides,
                kernel_id = excluded.kernel_id,
                deleted_at = NULL",
        )
        .bind(&id)
        .bind(&p.project_id)
        .bind(&p.name)
        .bind(&p.notes)
        .bind(to_json_array(&p.tags))
        .bind(to_json_array(&p.blocklists))
        .bind(&p.persona_id)
        .bind(seed)
        .bind(
            p.proxy_id
                .clone()
                .filter(|id| !id.is_empty())
                .or_else(|| p.proxy.as_ref().map(|x| x.id.clone())),
        )
        .bind(&p.timezone)
        .bind(p.languages.as_ref().map(|l| to_json_array(l)))
        .bind(to_json_array(&p.start_urls))
        .bind(now())
        .bind(p.status.trim())
        .bind(p.allow_no_proxy)
        .bind(serde_json::to_string(&p.overrides)?)
        .bind(kernel_id)
        .execute(&self.pool)
        .await?;
        Ok(id)
    }

    /// A new fingerprint seed for an existing profile. Separate from `upsert`
    /// on purpose: upsert never touches the seed, because an editor that could
    /// change it in passing would give a warmed account a different fingerprint
    /// without anyone meaning to. This is the meant version — asked for by
    /// name, confirmed in the interface, refused while the browser is open.
    pub async fn reseed_profile(&self, id: &str) -> anyhow::Result<i64> {
        let seed = random_seed();
        let n = sqlx::query("UPDATE profiles SET fp_seed = ? WHERE id = ? AND deleted_at IS NULL")
            .bind(seed)
            .bind(id)
            .execute(&self.pool)
            .await?
            .rows_affected();
        if n == 0 {
            anyhow::bail!("no such profile");
        }
        Ok(seed)
    }

    pub async fn delete_profile(&self, id: &str) -> anyhow::Result<()> {
        sqlx::query("UPDATE profiles SET deleted_at = ? WHERE id = ?")
            .bind(now())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn touch_opened(&self, id: &str) -> anyhow::Result<()> {
        sqlx::query("UPDATE profiles SET last_opened_at = ? WHERE id = ?")
            .bind(now())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// What is in the trash, newest first.
    ///
    /// Across every project rather than per project: someone looking for a
    /// profile they deleted by accident usually remembers the account, not
    /// which folder it was in.
    pub async fn deleted_profiles(&self) -> anyhow::Result<Vec<Profile>> {
        let rows = sqlx::query(
            "SELECT f.id, f.project_id, f.name, f.notes, f.tags, f.blocklists, f.status, f.persona_id, f.fp_seed,
                    f.timezone, f.languages, f.overrides, f.kernel_id, f.start_urls, f.allow_no_proxy, f.deleted_at AS last_opened_at,
                    x.id AS px_id, x.name AS px_name, x.kind AS px_kind, x.host AS px_host,
                    x.port AS px_port, x.username AS px_user, x.password AS px_pass,
                    x.last_country AS px_country, x.last_ip AS px_ip,
                    x.last_timezone AS px_tz, x.last_location AS px_loc
             FROM profiles f
             LEFT JOIN proxies x ON x.id = f.proxy_id AND x.deleted_at IS NULL
             WHERE f.deleted_at IS NOT NULL
             ORDER BY f.deleted_at DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(row_to_profile).collect())
    }

    /// Bring a profile back — and its project, if that went too.
    ///
    /// Without this, restoring a profile whose project was deleted puts it back
    /// into a project nothing lists, which is exactly the invisible state the
    /// trash exists to avoid.
    /// Bring a profile back.
    ///
    /// It used to un-delete the parent project too, because deleting a project
    /// trashed its profiles and restoring one otherwise put it somewhere
    /// invisible. Projects no longer take profiles with them, so that is gone —
    /// and a profile whose project was deleted meanwhile comes back to no
    /// project, which is a place the Profiles list shows.
    pub async fn restore_profile(&self, id: &str) -> anyhow::Result<()> {
        sqlx::query(
            "UPDATE profiles SET deleted_at = NULL,
                    project_id = (SELECT p.id FROM projects p
                                   WHERE p.id = profiles.project_id AND p.deleted_at IS NULL)
             WHERE id = ?",
        )
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Gone for good: the row and the browser data both.
    ///
    /// The directory goes too, because leaving a cookie jar on disk for a
    /// profile the operator believes they destroyed is the opposite of what
    /// "empty the trash" means. Deleted first — a failure there must not leave
    /// a row pointing at nothing, but an orphaned directory with no row is
    /// worse still.
    pub async fn purge_profile(&self, id: &str, dir: &Path) -> anyhow::Result<()> {
        if dir.exists() {
            std::fs::remove_dir_all(dir)?;
        }
        sqlx::query("DELETE FROM profiles WHERE id = ? AND deleted_at IS NOT NULL")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Rows that a soft delete hid. Used by the trash view and by the test that
    /// checks a delete is recoverable.
    pub async fn deleted_profile_exists(&self, id: &str) -> anyhow::Result<bool> {
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM profiles WHERE id = ? AND deleted_at IS NOT NULL",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?;
        Ok(n == 1)
    }

    // -----------------------------------------------------------------------
    // kernels / subscriptions / net-gateway bindings / launch guards
    // -----------------------------------------------------------------------

    pub async fn kernel_profile_counts(
        &self,
    ) -> anyhow::Result<std::collections::HashMap<String, i64>> {
        let rows = sqlx::query(
            "SELECT COALESCE(NULLIF(trim(kernel_id), ''), ?1) AS kid, count(*) AS cnt
             FROM profiles WHERE deleted_at IS NULL GROUP BY kid",
        )
        .bind(crate::kernels::DEFAULT_KERNEL_ID)
        .fetch_all(&self.pool)
        .await?;
        let mut out = std::collections::HashMap::new();
        for r in rows {
            let k: String = r.get("kid");
            let c: i64 = r.get("cnt");
            out.insert(k, c);
        }
        Ok(out)
    }

    pub async fn proxy_with_secrets(&self, id: &str) -> anyhow::Result<Option<Proxy>> {
        let row = sqlx::query(
            "SELECT id, name, kind, host, port, username, password, last_country, last_ip,
                    last_timezone, last_location, rotate_url, checker_url
             FROM proxies WHERE id = ? AND deleted_at IS NULL",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| {
            let mut p = row_to_proxy(&r);
            p.password = p.password.map(|v| self.vault.open_value(&v));
            p.rotate_url = p.rotate_url.map(|v| self.vault.open_value(&v));
            p
        }))
    }

    pub async fn subscriptions(&self) -> anyhow::Result<Vec<SubscriptionRow>> {
        let rows = sqlx::query(
            "SELECT id, name, url, format, auto_update_minutes, upload_bytes, download_bytes,
                    total_bytes, expire_timestamp, last_sync_at, last_error, created_at, updated_at
             FROM subscriptions ORDER BY updated_at DESC, name",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| SubscriptionRow {
                id: r.get("id"),
                name: r.get("name"),
                url: r.get("url"),
                format: r.get("format"),
                auto_update_minutes: r.get("auto_update_minutes"),
                upload_bytes: r.get("upload_bytes"),
                download_bytes: r.get("download_bytes"),
                total_bytes: r.get("total_bytes"),
                expire_timestamp: r.get("expire_timestamp"),
                last_sync_at: r.get("last_sync_at"),
                last_error: r.get("last_error"),
                created_at: r.get("created_at"),
                updated_at: r.get("updated_at"),
            })
            .collect())
    }

    pub async fn subscription(&self, id: &str) -> anyhow::Result<Option<SubscriptionRow>> {
        Ok(self.subscriptions().await?.into_iter().find(|s| s.id == id))
    }

    pub async fn upsert_subscription(
        &self,
        id: Option<&str>,
        name: &str,
        url: &str,
        format: Option<&str>,
        auto_update_minutes: i64,
    ) -> anyhow::Result<String> {
        let sid = id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(new_id);
        let ts = now();
        let fmt = format
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("auto");
        sqlx::query(
            "INSERT INTO subscriptions (id, name, url, format, auto_update_minutes, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               url = excluded.url,
               format = excluded.format,
               auto_update_minutes = excluded.auto_update_minutes,
               updated_at = excluded.updated_at",
        )
        .bind(&sid)
        .bind(name.trim())
        .bind(url.trim())
        .bind(fmt)
        .bind(auto_update_minutes)
        .bind(&ts)
        .bind(&ts)
        .execute(&self.pool)
        .await?;
        Ok(sid)
    }

    pub async fn record_subscription_sync_meta(
        &self,
        id: &str,
        format: &str,
        user_info: Option<&crate::net_gateway::SubscriptionUserInfo>,
        last_error: Option<&str>,
    ) -> anyhow::Result<()> {
        let ts = now();
        let (up, down, total, exp) = user_info
            .map(|u| (u.upload, u.download, u.total, u.expire))
            .unwrap_or((0, 0, 0, 0));
        sqlx::query(
            "UPDATE subscriptions
             SET format = ?, upload_bytes = ?, download_bytes = ?, total_bytes = ?, expire_timestamp = ?,
                 last_sync_at = ?, last_error = ?, updated_at = ?
             WHERE id = ?",
        )
        .bind(format)
        .bind(up)
        .bind(down)
        .bind(total)
        .bind(exp)
        .bind(&ts)
        .bind(last_error)
        .bind(&ts)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn delete_subscription(&self, id: &str) -> anyhow::Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query(
            "DELETE FROM subscription_nodes
             WHERE subscription_id = ?
               AND id NOT IN (SELECT primary_node_id FROM profile_gateway_bindings WHERE primary_node_id IS NOT NULL)
               AND id NOT IN (SELECT landing_node_id FROM profile_gateway_bindings WHERE landing_node_id IS NOT NULL)",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE subscription_nodes SET status = 'orphaned', is_orphaned = 1, subscription_id = NULL, updated_at = ?
             WHERE subscription_id = ?",
        )
        .bind(now())
        .bind(id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM subscriptions WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn subscription_nodes(
        &self,
        subscription_id: Option<&str>,
    ) -> anyhow::Result<Vec<SubscriptionNodeRow>> {
        let rows = sqlx::query(
            "SELECT id, subscription_id, node_uid, name, protocol, server, port, outbound_json,
                    country_code, exit_ip, timezone, latency_ms, udp_supported, status, is_orphaned, last_checked_at
             FROM subscription_nodes
             WHERE (?1 IS NULL OR subscription_id = ?1)
             ORDER BY is_orphaned ASC, status ASC, name ASC",
        )
        .bind(subscription_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(row_to_sub_node).collect())
    }

    pub async fn subscription_node(&self, id: &str) -> anyhow::Result<Option<SubscriptionNodeRow>> {
        let row = sqlx::query(
            "SELECT id, subscription_id, node_uid, name, protocol, server, port, outbound_json,
                    country_code, exit_ip, timezone, latency_ms, udp_supported, status, is_orphaned, last_checked_at
             FROM subscription_nodes WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(row_to_sub_node))
    }

    /// 3-way diff sync: updates existing `node_uid`, inserts new nodes, deletes unused missing nodes,
    /// and preserves any missing node still referenced by a profile as `orphaned`.
    pub async fn sync_subscription_nodes(
        &self,
        subscription_id: &str,
        incoming: &[crate::net_gateway::ParsedGatewayNode],
    ) -> anyhow::Result<(usize, usize, usize, usize)> {
        let existing = self.subscription_nodes(Some(subscription_id)).await?;
        let bound_rows = sqlx::query(
            "SELECT primary_node_id, landing_node_id FROM profile_gateway_bindings",
        )
        .fetch_all(&self.pool)
        .await?;
        let mut bound_ids = std::collections::HashSet::new();
        for r in bound_rows {
            if let Ok(Some(pid)) = r.try_get::<Option<String>, _>("primary_node_id") {
                bound_ids.insert(pid);
            }
            if let Ok(Some(lid)) = r.try_get::<Option<String>, _>("landing_node_id") {
                bound_ids.insert(lid);
            }
        }

        let by_uid: std::collections::HashMap<String, SubscriptionNodeRow> = existing
            .into_iter()
            .map(|n| (n.node_uid.clone(), n))
            .collect();
        let mut seen_uids = std::collections::HashSet::new();

        let ts = now();
        let mut tx = self.pool.begin().await?;
        let (mut added, mut updated, mut removed, mut orphaned) = (0usize, 0usize, 0usize, 0usize);

        for node in incoming {
            seen_uids.insert(node.node_uid.clone());
            let outbound_json = serde_json::to_string(&node.outbound)?;
            if let Some(old) = by_uid.get(&node.node_uid) {
                sqlx::query(
                    "UPDATE subscription_nodes
                     SET name = ?, protocol = ?, server = ?, port = ?, outbound_json = ?,
                         status = 'active', is_orphaned = 0, updated_at = ?
                     WHERE id = ?",
                )
                .bind(&node.name)
                .bind(&node.protocol)
                .bind(&node.server)
                .bind(i64::from(node.port))
                .bind(&outbound_json)
                .bind(&ts)
                .bind(&old.id)
                .execute(&mut *tx)
                .await?;
                updated += 1;
            } else {
                sqlx::query(
                    "INSERT INTO subscription_nodes
                        (id, subscription_id, node_uid, name, protocol, server, port, outbound_json,
                         status, is_orphaned, created_at, updated_at)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'active', 0, ?, ?)",
                )
                .bind(new_id())
                .bind(subscription_id)
                .bind(&node.node_uid)
                .bind(&node.name)
                .bind(&node.protocol)
                .bind(&node.server)
                .bind(i64::from(node.port))
                .bind(&outbound_json)
                .bind(&ts)
                .bind(&ts)
                .execute(&mut *tx)
                .await?;
                added += 1;
            }
        }

        for (uid, old) in by_uid {
            if seen_uids.contains(&uid) {
                continue;
            }
            if bound_ids.contains(&old.id) {
                sqlx::query(
                    "UPDATE subscription_nodes
                     SET status = 'orphaned', is_orphaned = 1, updated_at = ?
                     WHERE id = ?",
                )
                .bind(&ts)
                .bind(&old.id)
                .execute(&mut *tx)
                .await?;
                orphaned += 1;
            } else {
                sqlx::query("DELETE FROM subscription_nodes WHERE id = ?")
                    .bind(&old.id)
                    .execute(&mut *tx)
                    .await?;
                removed += 1;
            }
        }

        tx.commit().await?;
        Ok((added, updated, removed, orphaned))
    }

    pub async fn upsert_manual_nodes(
        &self,
        nodes: &[crate::net_gateway::ParsedGatewayNode],
    ) -> anyhow::Result<Vec<String>> {
        let ts = now();
        let mut ids = Vec::with_capacity(nodes.len());
        let mut tx = self.pool.begin().await?;
        for node in nodes {
            let outbound_json = serde_json::to_string(&node.outbound)?;
            let existing: Option<String> = sqlx::query_scalar(
                "SELECT id FROM subscription_nodes WHERE subscription_id IS NULL AND node_uid = ?",
            )
            .bind(&node.node_uid)
            .fetch_optional(&mut *tx)
            .await?;

            if let Some(eid) = existing {
                sqlx::query(
                    "UPDATE subscription_nodes
                     SET name = ?, protocol = ?, server = ?, port = ?, outbound_json = ?,
                         status = 'active', is_orphaned = 0, updated_at = ?
                     WHERE id = ?",
                )
                .bind(&node.name)
                .bind(&node.protocol)
                .bind(&node.server)
                .bind(i64::from(node.port))
                .bind(&outbound_json)
                .bind(&ts)
                .bind(&eid)
                .execute(&mut *tx)
                .await?;
                ids.push(eid);
            } else {
                let id = new_id();
                sqlx::query(
                    "INSERT INTO subscription_nodes
                        (id, subscription_id, node_uid, name, protocol, server, port, outbound_json,
                         status, is_orphaned, created_at, updated_at)
                     VALUES (?, NULL, ?, ?, ?, ?, ?, ?, 'active', 0, ?, ?)",
                )
                .bind(&id)
                .bind(&node.node_uid)
                .bind(&node.name)
                .bind(&node.protocol)
                .bind(&node.server)
                .bind(i64::from(node.port))
                .bind(&outbound_json)
                .bind(&ts)
                .bind(&ts)
                .execute(&mut *tx)
                .await?;
                ids.push(id);
            }
        }
        tx.commit().await?;
        Ok(ids)
    }

    pub async fn delete_subscription_node(&self, id: &str) -> anyhow::Result<()> {
        let bound: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM profile_gateway_bindings WHERE primary_node_id = ? OR landing_node_id = ?",
        )
        .bind(id)
        .bind(id)
        .fetch_one(&self.pool)
        .await?;
        if bound > 0 {
            anyhow::bail!("该节点当前正被至少一个环境绑定，请先解除环境代理绑定后再删除");
        }
        sqlx::query("DELETE FROM subscription_nodes WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn update_subscription_node(
        &self,
        id: &str,
        name: &str,
        protocol: &str,
        server: &str,
        port: u16,
        outbound_json: &str,
    ) -> anyhow::Result<SubscriptionNodeRow> {
        let name = name.trim();
        let protocol = protocol.trim();
        let server = server.trim();
        if name.is_empty() {
            anyhow::bail!("节点名称不能为空");
        }
        if protocol.is_empty() {
            anyhow::bail!("协议类型不能为空");
        }
        if server.is_empty() {
            anyhow::bail!("服务器地址不能为空");
        }
        if port == 0 {
            anyhow::bail!("请输入有效端口 (1-65535)");
        }
        let parsed: serde_json::Value = serde_json::from_str(outbound_json)
            .map_err(|e| anyhow::anyhow!("出站 JSON 格式无效: {e}"))?;
        let obj = parsed
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("出站配置必须是 JSON 对象"))?;
        let has_type = obj
            .get("type")
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.trim().is_empty());
        if !has_type {
            anyhow::bail!("出站 JSON 缺少非空 \"type\" 字段");
        }
        if self.subscription_node(id).await?.is_none() {
            anyhow::bail!("未找到节点: {id}");
        }

        let ts = now();
        let compact = serde_json::to_string(&parsed)?;
        sqlx::query(
            "UPDATE subscription_nodes
             SET name = ?, protocol = ?, server = ?, port = ?, outbound_json = ?, updated_at = ?
             WHERE id = ?",
        )
        .bind(name)
        .bind(protocol)
        .bind(server)
        .bind(i64::from(port))
        .bind(&compact)
        .bind(&ts)
        .bind(id)
        .execute(&self.pool)
        .await?;

        self.subscription_node(id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("更新后未找到节点: {id}"))
    }

    pub async fn update_node_probe_results(
        &self,
        results: &[crate::net_gateway::GatewayProbeResult],
    ) -> anyhow::Result<()> {
        let ts = now();
        let mut tx = self.pool.begin().await?;
        for r in results {
            let (cc, ip, tz) = r
                .exit_profile
                .as_ref()
                .map(|e| (Some(e.country_code.as_str()), Some(e.ip.as_str()), Some(e.timezone.as_str())))
                .unwrap_or((None, None, None));
            sqlx::query(
                "UPDATE subscription_nodes
                 SET status = CASE WHEN ? THEN 'healthy' ELSE 'failed' END,
                     latency_ms = ?,
                     udp_supported = ?,
                     country_code = COALESCE(NULLIF(?, ''), country_code),
                     exit_ip = COALESCE(NULLIF(?, ''), exit_ip),
                     timezone = COALESCE(NULLIF(?, ''), timezone),
                     last_checked_at = ?,
                     updated_at = ?
                 WHERE node_uid = ?",
            )
            .bind(r.success)
            .bind(r.success.then_some(r.latency_ms))
            .bind(r.udp_supported)
            .bind(cc)
            .bind(ip)
            .bind(tz)
            .bind(&ts)
            .bind(&ts)
            .bind(&r.node_uid)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn get_gateway_binding(
        &self,
        profile_id: &str,
    ) -> anyhow::Result<Option<ProfileGatewayBindingRow>> {
        let row = sqlx::query(
            "SELECT profile_id, mode, primary_node_id, landing_node_id, landing_proxy_id,
                    routing_policy, bypass_domains_json, expected_ip, expected_country,
                    strict_unique_ip, check_ip_change, check_country_change, auto_trip_on_drift, updated_at
             FROM profile_gateway_bindings WHERE profile_id = ?",
        )
        .bind(profile_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| ProfileGatewayBindingRow {
            profile_id: r.get("profile_id"),
            mode: r.get("mode"),
            primary_node_id: r.get("primary_node_id"),
            landing_node_id: r.get("landing_node_id"),
            landing_proxy_id: r.get("landing_proxy_id"),
            routing_policy: r.get("routing_policy"),
            bypass_domains: from_json_array(r.get("bypass_domains_json")),
            expected_ip: r.get("expected_ip"),
            expected_country: r.get("expected_country"),
            strict_unique_ip: r.get("strict_unique_ip"),
            check_ip_change: r.get("check_ip_change"),
            check_country_change: r.get("check_country_change"),
            auto_trip_on_drift: r.get("auto_trip_on_drift"),
            updated_at: r.get("updated_at"),
        }))
    }

    pub async fn upsert_gateway_binding(&self, b: &ProfileGatewayBindingRow) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO profile_gateway_bindings
                (profile_id, mode, primary_node_id, landing_node_id, landing_proxy_id,
                 routing_policy, bypass_domains_json, expected_ip, expected_country,
                 strict_unique_ip, check_ip_change, check_country_change, auto_trip_on_drift, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(profile_id) DO UPDATE SET
                 mode = excluded.mode,
                 primary_node_id = excluded.primary_node_id,
                 landing_node_id = excluded.landing_node_id,
                 landing_proxy_id = excluded.landing_proxy_id,
                 routing_policy = excluded.routing_policy,
                 bypass_domains_json = excluded.bypass_domains_json,
                 expected_ip = excluded.expected_ip,
                 expected_country = excluded.expected_country,
                 strict_unique_ip = excluded.strict_unique_ip,
                 check_ip_change = excluded.check_ip_change,
                 check_country_change = excluded.check_country_change,
                 auto_trip_on_drift = excluded.auto_trip_on_drift,
                 updated_at = excluded.updated_at",
        )
        .bind(&b.profile_id)
        .bind(&b.mode)
        .bind(&b.primary_node_id)
        .bind(&b.landing_node_id)
        .bind(&b.landing_proxy_id)
        .bind(&b.routing_policy)
        .bind(to_json_array(&b.bypass_domains))
        .bind(&b.expected_ip)
        .bind(&b.expected_country)
        .bind(b.strict_unique_ip)
        .bind(b.check_ip_change)
        .bind(b.check_country_change)
        .bind(b.auto_trip_on_drift)
        .bind(now())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn clear_gateway_binding(&self, profile_id: &str) -> anyhow::Result<()> {
        sqlx::query("DELETE FROM profile_gateway_bindings WHERE profile_id = ?")
            .bind(profile_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn find_unique_ip_conflict(
        &self,
        profile_id: &str,
        expected_ip: Option<&str>,
        primary_node_id: Option<&str>,
    ) -> anyhow::Result<Option<String>> {
        if let Some(ip) = expected_ip.map(str::trim).filter(|s| !s.is_empty()) {
            let other: Option<String> = sqlx::query_scalar(
                "SELECT p.name FROM profile_gateway_bindings b
                 JOIN profiles p ON p.id = b.profile_id AND p.deleted_at IS NULL
                 WHERE b.profile_id != ? AND b.strict_unique_ip = 1 AND trim(COALESCE(b.expected_ip, '')) = ?
                 LIMIT 1",
            )
            .bind(profile_id)
            .bind(ip)
            .fetch_optional(&self.pool)
            .await?;
            if other.is_some() {
                return Ok(other);
            }
        }
        if let Some(nid) = primary_node_id.map(str::trim).filter(|s| !s.is_empty()) {
            let other: Option<String> = sqlx::query_scalar(
                "SELECT p.name FROM profile_gateway_bindings b
                 JOIN profiles p ON p.id = b.profile_id AND p.deleted_at IS NULL
                 WHERE b.profile_id != ? AND b.strict_unique_ip = 1
                   AND (b.primary_node_id = ? OR b.landing_node_id = ?)
                 LIMIT 1",
            )
            .bind(profile_id)
            .bind(nid)
            .bind(nid)
            .fetch_optional(&self.pool)
            .await?;
            if other.is_some() {
                return Ok(other);
            }
        }
        Ok(None)
    }

    pub async fn get_launch_guard(
        &self,
        profile_id: &str,
    ) -> anyhow::Result<Option<ProfileLaunchGuardRow>> {
        let row = sqlx::query(
            "SELECT profile_id, last_exit_ip, last_exit_country, last_exit_timezone,
                    last_kernel_id, last_proxy_fingerprint, last_fingerprint_hash,
                    last_fingerprint_summary_json, locked, lock_reason, anomalies_json,
                    locked_at, unlocked_at, last_launch_at, updated_at
             FROM profile_launch_guards WHERE profile_id = ?",
        )
        .bind(profile_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(row_to_launch_guard))
    }

    pub async fn list_locked_launch_guards(&self) -> anyhow::Result<Vec<ProfileLaunchGuardRow>> {
        let rows = sqlx::query(
            "SELECT g.profile_id, g.last_exit_ip, g.last_exit_country, g.last_exit_timezone,
                    g.last_kernel_id, g.last_proxy_fingerprint, g.last_fingerprint_hash,
                    g.last_fingerprint_summary_json, g.locked, g.lock_reason, g.anomalies_json,
                    g.locked_at, g.unlocked_at, g.last_launch_at, g.updated_at
             FROM profile_launch_guards g
             JOIN profiles p ON p.id = g.profile_id AND p.deleted_at IS NULL
             WHERE g.locked = 1
             ORDER BY g.updated_at DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(row_to_launch_guard).collect())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_launch_guard_baseline(
        &self,
        profile_id: &str,
        exit_ip: Option<&str>,
        exit_country: Option<&str>,
        exit_timezone: Option<&str>,
        kernel_id: Option<&str>,
        proxy_fingerprint: Option<&str>,
        fingerprint_hash: &str,
        fingerprint_summary_json: &str,
    ) -> anyhow::Result<()> {
        let ts = now();
        sqlx::query(
            "INSERT INTO profile_launch_guards
                (profile_id, last_exit_ip, last_exit_country, last_exit_timezone,
                 last_kernel_id, last_proxy_fingerprint, last_fingerprint_hash,
                 last_fingerprint_summary_json, locked, lock_reason, anomalies_json,
                 last_launch_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0, NULL, '[]', ?, ?)
             ON CONFLICT(profile_id) DO UPDATE SET
                 last_exit_ip = excluded.last_exit_ip,
                 last_exit_country = excluded.last_exit_country,
                 last_exit_timezone = excluded.last_exit_timezone,
                 last_kernel_id = excluded.last_kernel_id,
                 last_proxy_fingerprint = excluded.last_proxy_fingerprint,
                 last_fingerprint_hash = excluded.last_fingerprint_hash,
                 last_fingerprint_summary_json = excluded.last_fingerprint_summary_json,
                 locked = 0,
                 lock_reason = NULL,
                 anomalies_json = '[]',
                 last_launch_at = excluded.last_launch_at,
                 updated_at = excluded.updated_at",
        )
        .bind(profile_id)
        .bind(exit_ip)
        .bind(exit_country)
        .bind(exit_timezone)
        .bind(kernel_id)
        .bind(proxy_fingerprint)
        .bind(fingerprint_hash)
        .bind(fingerprint_summary_json)
        .bind(&ts)
        .bind(&ts)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn set_launch_guard_locked(
        &self,
        profile_id: &str,
        locked: bool,
        reason: &str,
        anomalies_json: &str,
    ) -> anyhow::Result<()> {
        let ts = now();
        sqlx::query(
            "INSERT INTO profile_launch_guards
                (profile_id, locked, lock_reason, anomalies_json, locked_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(profile_id) DO UPDATE SET
                 locked = excluded.locked,
                 lock_reason = excluded.lock_reason,
                 anomalies_json = excluded.anomalies_json,
                 locked_at = excluded.locked_at,
                 updated_at = excluded.updated_at",
        )
        .bind(profile_id)
        .bind(locked)
        .bind(reason)
        .bind(anomalies_json)
        .bind(&ts)
        .bind(&ts)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn unlock_launch_guard(&self, profile_id: &str) -> anyhow::Result<()> {
        let ts = now();
        // Reset both the lock flag and the stale baseline snapshot so the
        // operator's explicit unlock accepts the upcoming launch environment as
        // the new trusted baseline rather than immediately re-locking against the
        // old exit IP / proxy / fingerprint.
        sqlx::query(
            "UPDATE profile_launch_guards
             SET locked = 0,
                 lock_reason = NULL,
                 anomalies_json = '[]',
                 last_exit_ip = NULL,
                 last_exit_country = NULL,
                 last_exit_timezone = NULL,
                 last_kernel_id = NULL,
                 last_proxy_fingerprint = NULL,
                 last_fingerprint_hash = NULL,
                 last_fingerprint_summary_json = NULL,
                 unlocked_at = ?,
                 updated_at = ?
             WHERE profile_id = ?",
        )
        .bind(&ts)
        .bind(&ts)
        .bind(profile_id)
        .execute(&self.pool)
        .await?;

        sqlx::query(
            "UPDATE profile_gateway_bindings
             SET expected_ip = NULL,
                 expected_country = NULL,
                 updated_at = ?
             WHERE profile_id = ?",
        )
        .bind(&ts)
        .bind(profile_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

fn row_to_sub_node(r: sqlx::sqlite::SqliteRow) -> SubscriptionNodeRow {
    SubscriptionNodeRow {
        id: r.get("id"),
        subscription_id: r.get("subscription_id"),
        node_uid: r.get("node_uid"),
        name: r.get("name"),
        protocol: r.get("protocol"),
        server: r.get("server"),
        port: r.get::<i64, _>("port") as u16,
        outbound_json: r.get("outbound_json"),
        country_code: r.get("country_code"),
        exit_ip: r.get("exit_ip"),
        timezone: r.get("timezone"),
        latency_ms: r.get("latency_ms"),
        udp_supported: r.get("udp_supported"),
        status: r.get("status"),
        is_orphaned: r.get("is_orphaned"),
        last_checked_at: r.get("last_checked_at"),
    }
}

fn row_to_launch_guard(r: sqlx::sqlite::SqliteRow) -> ProfileLaunchGuardRow {
    ProfileLaunchGuardRow {
        profile_id: r.get("profile_id"),
        last_exit_ip: r.get("last_exit_ip"),
        last_exit_country: r.get("last_exit_country"),
        last_exit_timezone: r.get("last_exit_timezone"),
        last_kernel_id: r.get("last_kernel_id"),
        last_proxy_fingerprint: r.get("last_proxy_fingerprint"),
        last_fingerprint_hash: r.get("last_fingerprint_hash"),
        last_fingerprint_summary_json: r.get("last_fingerprint_summary_json"),
        locked: r.get("locked"),
        lock_reason: r.get("lock_reason"),
        anomalies_json: r.get("anomalies_json"),
        locked_at: r.get("locked_at"),
        unlocked_at: r.get("unlocked_at"),
        last_launch_at: r.get("last_launch_at"),
        updated_at: r.get("updated_at"),
    }
}

fn row_to_profile(r: sqlx::sqlite::SqliteRow) -> Profile {
    Profile {
        id: r.get("id"),
        project_id: r.get("project_id"),
        project_name: r.try_get("project_name").unwrap_or(None),
        name: r.get("name"),
        notes: r.get("notes"),
        tags: from_json_array(r.get("tags")),
        // Never in the local database: they arrive with a team launch.
        inline_lists: Vec::new(),
        // try_get rather than get: a database written before the column
        // existed has no such value, and a profile without a blocklist is the
        // ordinary case rather than a fault.
        blocklists: r
            .try_get::<String, _>("blocklists")
            .map(|s| from_json_array(s))
            .unwrap_or_default(),
        status: r.try_get::<String, _>("status").unwrap_or_default(),
        // try_get, like the columns above it: a database written before this
        // one existed answers "no", which is the safe answer and the old one.
        allow_no_proxy: r.try_get::<bool, _>("allow_no_proxy").unwrap_or(false),
        persona_id: r.get("persona_id"),
        fp_seed: r.get("fp_seed"),
        timezone: r.get("timezone"),
        languages: r.get::<Option<String>, _>("languages").map(from_json_array),
        // A value that no longer parses (a field renamed in a later version,
        // read by an older one) falls back to "as the persona has it" rather
        // than hiding the profile: the machine it opens as is still a real one.
        overrides: r
            .try_get::<String, _>("overrides")
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default(),
        kernel_id: Some(
            r.try_get::<String, _>("kernel_id")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| crate::kernels::DEFAULT_KERNEL_ID.to_string()),
        ),
        start_urls: from_json_array(r.get("start_urls")),
        last_opened_at: r.get("last_opened_at"),
        // Reading: the id on its own as well as the whole proxy, so a caller
        // that loads a profile, changes a field and saves it back sends the
        // reference rather than a copy of somebody's credentials.
        proxy_id: r.get::<Option<String>, _>("px_id"),
        proxy: r.get::<Option<String>, _>("px_id").map(|id| Proxy {
            id,
            name: r.get("px_name"),
            kind: r.get("px_kind"),
            host: r.get("px_host"),
            port: r.get::<i64, _>("px_port") as u16,
            username: r.get("px_user"),
            // Left sealed here on purpose: the profile list renders a host and
            // a country, never a password, and a secret that is not decrypted
            // is a secret that cannot leak through a list view.
            password: None,
            last_country: r.get("px_country"),
            last_ip: r.get("px_ip"),
            last_timezone: r.try_get("px_tz").unwrap_or(None),
            last_location: r.try_get("px_loc").unwrap_or(None),
            // Not selected in the profile join: a rotation link usually embeds
            // an API key, and no list view has any use for it.
            rotate_url: None,
            checker_url: None,
        }),
    }
}

fn row_to_proxy(r: &sqlx::sqlite::SqliteRow) -> Proxy {
    Proxy {
        id: r.get("id"),
        name: r.get("name"),
        kind: r.get("kind"),
        host: r.get("host"),
        port: r.get::<i64, _>("port") as u16,
        username: r.get("username"),
        password: r.get("password"),
        last_country: r.get("last_country"),
        last_ip: r.get("last_ip"),
        last_timezone: r.try_get("last_timezone").unwrap_or(None),
        last_location: r.try_get("last_location").unwrap_or(None),
        rotate_url: r.get("rotate_url"),
        checker_url: r.get("checker_url"),
    }
}

fn from_json_array(raw: String) -> Vec<String> {
    serde_json::from_str(&raw).unwrap_or_default()
}

fn to_json_array(v: &[String]) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "[]".into())
}

fn new_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

fn now() -> String {
    // RFC 3339 in UTC, the same shape the server emits, so a local export and a
    // server response never need different parsing.
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

fn random_seed() -> i64 {
    use rand::Rng;
    // Positive: SQLite integers are signed and the seed reaches the core as a
    // u64, so a negative value would change meaning on the way.
    rand::thread_rng().gen_range(1..i64::MAX)
}

#[cfg(test)]
mod credential_tests {
    use super::*;

    async fn store_with_a_profile(tag: &str) -> (crate::tmp::TempDir, Store, String) {
        let dir = crate::tmp::TempDir::new(tag);
        let store = Store::open_for_tests(&dir.join("t.db")).await.unwrap();
        let id = store
            .upsert_profile(&Profile {
                id: String::new(),
                project_id: None,
                project_name: None,
                allow_no_proxy: false,
                name: "acct".into(),
                notes: String::new(),
                status: String::new(),
                tags: vec![],
                blocklists: Vec::new(),
                inline_lists: Vec::new(),
                persona_id: "x".into(),
                fp_seed: 1,
                proxy: None,
                proxy_id: None,
                timezone: None,
                languages: None,
                overrides: Default::default(),
                kernel_id: None,
                start_urls: vec![],
                last_opened_at: None,
            })
            .await
            .unwrap();
        (dir, store, id)
    }

    /// The permission to open without a proxy has to survive being written and
    /// read back, and a profile that never asked for it has to come back
    /// without it. The column is added by ALTER on databases that predate it,
    /// so "off" is what every existing profile keeps.
    #[tokio::test]
    async fn permission_to_open_without_a_proxy_round_trips_and_defaults_to_off() {
        let (_d, store, id) = store_with_a_profile("no-proxy-flag").await;

        let before = store.profiles(None).await.unwrap();
        let before = before.iter().find(|p| p.id == id).expect("the profile");
        assert!(!before.allow_no_proxy, "a profile nobody asked about keeps the refusal");

        let mut changed = before.clone();
        changed.allow_no_proxy = true;
        store.upsert_profile(&changed).await.unwrap();

        let after = store.profiles(None).await.unwrap();
        let after = after.iter().find(|p| p.id == id).expect("the profile");
        assert!(after.allow_no_proxy, "the permission was not kept");
    }

    #[tokio::test]
    async fn a_seed_is_sealed_on_disk_and_readable_through_the_store() {
        let (_d, store, profile_id) = store_with_a_profile("cred-seal").await;
        let id = store
            .upsert_credential(&Credential {
                id: String::new(),
                profile_id: profile_id.clone(),
                label: "the account".into(),
                site: "example.com".into(),
                username: Some("alice".into()),
                password: Some("hunter2".into()),
                totp: Some("JBSWY3DPEHPK3PXP".into()),
                notes: String::new(),
            })
            .await
            .unwrap();

        // What the row actually holds. This file sits beside the profile
        // directories and is backed up with them, so a seed in the clear here
        // is a seed in every backup, forever.
        let (pw, seed): (Option<String>, Option<String>) =
            sqlx::query_as("SELECT password, totp FROM credentials WHERE id = ?")
                .bind(&id)
                .fetch_one(&store.pool)
                .await
                .unwrap();
        let pw = pw.unwrap();
        let seed = seed.unwrap();
        assert!(!pw.contains("hunter2"), "the password is in the clear: {pw}");
        assert!(!seed.contains("JBSWY3DP"), "the seed is in the clear: {seed}");

        // And back out again.
        let read = store.credentials(&profile_id).await.unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].password.as_deref(), Some("hunter2"));
        // Normalised to a URI so the digits, period and hash travel with it.
        let stored = read[0].totp.as_deref().unwrap();
        assert!(stored.starts_with("otpauth://totp/"), "{stored}");
        assert!(stored.contains("algorithm=SHA1"), "{stored}");
    }

    #[tokio::test]
    async fn a_seed_that_is_not_a_seed_is_refused_when_it_is_typed() {
        // In front of the person who pasted it, rather than at the moment they
        // need a code to get into an account.
        let (_d, store, profile_id) = store_with_a_profile("cred-bad").await;
        let err = store
            .upsert_credential(&Credential {
                id: String::new(),
                profile_id,
                label: "bad".into(),
                site: String::new(),
                username: None,
                password: None,
                totp: Some("this is not base32!".into()),
                notes: String::new(),
            })
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("base32"), "{err}");
    }

    #[tokio::test]
    async fn removing_a_login_removes_it() {
        // Hard delete, unlike a profile: a soft-deleted password is a password
        // still in the file.
        let (_d, store, profile_id) = store_with_a_profile("cred-del").await;
        let id = store
            .upsert_credential(&Credential {
                id: String::new(),
                profile_id: profile_id.clone(),
                label: "gone".into(),
                site: String::new(),
                username: None,
                password: Some("secret".into()),
                totp: None,
                notes: String::new(),
            })
            .await
            .unwrap();
        store.delete_credential(&id).await.unwrap();
        assert!(store.credentials(&profile_id).await.unwrap().is_empty());
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM credentials")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(left, 0, "a deleted login is still in the database");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store that owns its directory. The guard has to outlive the pool —
    /// SQLite writes its journal next to the database — so the two travel
    /// together and the test sees a plain `Store`.
    struct TestStore {
        store: Store,
        _dir: crate::tmp::TempDir,
    }

    impl std::ops::Deref for TestStore {
        type Target = Store;
        fn deref(&self) -> &Store {
            &self.store
        }
    }

    async fn store() -> TestStore {
        let dir = crate::tmp::TempDir::new("test");
        let store = Store::open_for_tests(&dir.join("t.db")).await.unwrap();
        TestStore { store, _dir: dir }
    }

    fn blank(project: &str, name: &str) -> Profile {
        Profile {
            id: String::new(),
            project_id: Some(project.into()),
            project_name: None,
            allow_no_proxy: false,
            name: name.into(),
            notes: String::new(),
            status: String::new(),
            tags: vec![],
            blocklists: Vec::new(),
            inline_lists: Vec::new(),
            persona_id: "macos-15-m-series-1728x1117".into(),
            fp_seed: 0,
            proxy: None,
            proxy_id: None,
            timezone: None,
            languages: None,
            overrides: Default::default(),
            kernel_id: Some("fury-chromium-158".into()),
            start_urls: vec![],
            last_opened_at: None,
        }
    }

    #[tokio::test]
    async fn a_fresh_install_lands_in_a_project() {
        let s = store().await;
        let id = s.default_project().await.unwrap();
        // Called again it must not make a second one, or every launch would add
        // a project to the sidebar.
        assert_eq!(id, s.default_project().await.unwrap());
        assert_eq!(s.projects().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_new_profile_gets_a_seed_of_its_own() {
        let s = store().await;
        let project = s.default_project().await.unwrap();
        s.upsert_profile(&blank(&project, "a")).await.unwrap();
        s.upsert_profile(&blank(&project, "b")).await.unwrap();

        let all = s.profiles(Some(&project)).await.unwrap();
        assert_eq!(all.len(), 2);
        assert_ne!(all[0].fp_seed, all[1].fp_seed, "two profiles shared a seed");
        assert!(all.iter().all(|p| p.fp_seed > 0));
    }

    #[tokio::test]
    async fn editing_a_profile_does_not_move_its_fingerprint() {
        // The whole point of a warmed account: renaming it, retagging it or
        // changing its proxy must leave the machine it claims to be alone.
        let s = store().await;
        let project = s.default_project().await.unwrap();
        let mut p = blank(&project, "shop");
        p.id = s.upsert_profile(&p).await.unwrap();
        let seed = s.profile(&p.id).await.unwrap().unwrap().fp_seed;

        p.name = "shop renamed".into();
        p.tags = vec!["de".into()];
        s.upsert_profile(&p).await.unwrap();

        assert_eq!(s.profile(&p.id).await.unwrap().unwrap().fp_seed, seed);
    }

    #[tokio::test]
    async fn deleting_a_proxy_keeps_the_profiles_that_used_it() {
        let s = store().await;
        let project = s.default_project().await.unwrap();
        let proxy_id = s
            .upsert_proxy(&Proxy {
                id: String::new(),
                name: "eu".into(),
                kind: "socks5".into(),
                host: "exit.example".into(),
                port: 1080,
                username: None,
                password: None,
                last_country: None,
                last_ip: None,
                last_timezone: None,
                last_location: None,
                rotate_url: None,
                checker_url: None,
            })
            .await
            .unwrap();

        let mut p = blank(&project, "shop");
        p.proxy = Some(Proxy {
            id: proxy_id.clone(),
            name: String::new(),
            kind: String::new(),
            host: String::new(),
            port: 0,
            username: None,
            password: None,
            last_country: None,
            last_ip: None,
            last_timezone: None,
            last_location: None,
            rotate_url: None,
            checker_url: None,
        });
        p.id = s.upsert_profile(&p).await.unwrap();
        s.delete_proxy(&proxy_id).await.unwrap();

        let after = s.profiles(Some(&project)).await.unwrap();
        assert_eq!(after.len(), 1, "the profile went with the proxy");
        assert!(after[0].proxy.is_none());
    }

    #[tokio::test]
    async fn a_deleted_profile_leaves_the_list_but_not_the_database() {
        let s = store().await;
        let project = s.default_project().await.unwrap();
        let id = s.upsert_profile(&blank(&project, "shop")).await.unwrap();
        s.delete_profile(&id).await.unwrap();

        assert!(s.profiles(Some(&project)).await.unwrap().is_empty());
        assert!(s.profile(&id).await.unwrap().is_none());
        // Still recoverable — that is what the trash in docs/12 restores from.
        assert!(s.deleted_profile_exists(&id).await.unwrap());
    }

    #[tokio::test]
    async fn deleting_a_project_keeps_its_profiles() {
        // Two wrong answers preceded this one. First the project was hidden and
        // the profiles left pointing at it, so they appeared in no list at all.
        // Then they were trashed along with it — visible, but a folder had
        // become a way to destroy months of warmed accounts. Neither is right:
        // the profile is the asset and it outlives every filing decision.
        let s = store().await;
        let project = s.default_project().await.unwrap();
        s.upsert_profile(&blank(&project, "warmed")).await.unwrap();

        assert_eq!(s.delete_project(&project).await.unwrap(), 1, "nothing was detached");
        assert!(s.projects().await.unwrap().is_empty());
        assert!(s.deleted_profiles().await.unwrap().is_empty(), "the profile went to the trash");

        let all = s.profiles(None).await.unwrap();
        assert_eq!(all.len(), 1, "the profile disappeared with its project");
        assert_eq!(all[0].name, "warmed");
        assert_eq!(all[0].project_id, None, "still filed under a deleted project");
    }

    #[tokio::test]
    async fn a_checked_exit_is_remembered_for_the_launch_that_follows_it() {
        // A profile with no timezone of its own follows its exit, and the
        // launch reads it from here rather than paying for a round trip.
        let s = store().await;
        let id = s
            .upsert_proxy(&Proxy {
                id: String::new(),
                name: "eu".into(),
                kind: "socks5".into(),
                host: "exit.example".into(),
                port: 1080,
                username: None,
                password: None,
                last_country: None,
                last_ip: None,
                last_timezone: None,
                last_location: None,
                rotate_url: None,
                checker_url: None,
            })
            .await
            .unwrap();

        s.record_exit(&id, Some("203.0.113.7"), Some("DE"), Some("Europe/Berlin"), Some("52.52,13.405"))
            .await
            .unwrap();

        let stored = s.proxies().await.unwrap();
        assert_eq!(stored[0].last_timezone.as_deref(), Some("Europe/Berlin"));
        assert_eq!(stored[0].last_country.as_deref(), Some("DE"));

        // And the launch path sees it through the profile join, which is the
        // only place it matters.
        let project = s.default_project().await.unwrap();
        let mut p = blank(&project, "follows its exit");
        p.timezone = None;
        p.proxy = Some(Proxy {
            id: id.clone(),
            name: String::new(),
            kind: String::new(),
            host: String::new(),
            port: 0,
            username: None,
            password: None,
            last_country: None,
            last_ip: None,
            last_timezone: None,
            last_location: None,
            rotate_url: None,
            checker_url: None,
        });
        let pid = s.upsert_profile(&p).await.unwrap();
        let launched = s.profile(&pid).await.unwrap().unwrap();
        assert_eq!(
            launched.proxy.unwrap().last_timezone.as_deref(),
            Some("Europe/Berlin"),
            "the launch path cannot see the exit it is supposed to follow"
        );
    }

    #[tokio::test]
    async fn the_launch_path_gets_the_proxy_password_and_the_list_does_not() {
        // Most residential and mobile proxies are sold with credentials. The
        // list blanks the password by design; the launch path must not, or the
        // relay dials anonymously and the upstream answers 407 — which is to
        // say authenticated proxies do not work at all.
        let s = store().await;
        let project = s.default_project().await.unwrap();
        let proxy_id = s
            .upsert_proxy(&Proxy {
                id: String::new(),
                name: "eu".into(),
                kind: "socks5".into(),
                host: "exit.example".into(),
                port: 1080,
                username: Some("bob".into()),
                password: Some("s3cr3t".into()),
                last_country: None,
                last_ip: None,
                last_timezone: None,
                last_location: None,
                rotate_url: None,
                checker_url: None,
            })
            .await
            .unwrap();

        let mut p = blank(&project, "warmed");
        p.proxy = Some(Proxy {
            id: proxy_id,
            name: String::new(),
            kind: String::new(),
            host: String::new(),
            port: 0,
            username: None,
            password: None,
            last_country: None,
            last_ip: None,
            last_timezone: None,
            last_location: None,
            rotate_url: None,
            checker_url: None,
        });
        let id = s.upsert_profile(&p).await.unwrap();

        let launched = s.profile(&id).await.unwrap().unwrap();
        let proxy = launched.proxy.expect("the profile lost its proxy");
        assert_eq!(proxy.password.as_deref(), Some("s3cr3t"));
        assert_eq!(
            proxy.url(),
            "socks5://bob:s3cr3t@exit.example:1080",
            "the relay would dial without credentials"
        );

        // And the listing still shows nothing it does not need to.
        let listed = s.profiles(None).await.unwrap();
        assert_eq!(listed[0].proxy.as_ref().unwrap().password, None);
    }

    #[tokio::test]
    async fn profiles_lists_every_project_at_once() {
        let s = store().await;
        let a = s.create_project("Shops", "").await.unwrap();
        let b = s.create_project("Ads", "").await.unwrap();
        s.upsert_profile(&blank(&a, "etsy")).await.unwrap();
        s.upsert_profile(&blank(&b, "meta")).await.unwrap();

        let all = s.profiles(None).await.unwrap();
        assert_eq!(all.len(), 2, "the flat list is the master list");
        // And it says where each one is filed, so the view can show it without
        // a request per row.
        let names: Vec<_> = all.iter().map(|p| p.project_name.as_deref()).collect();
        assert!(names.contains(&Some("Shops")) && names.contains(&Some("Ads")));

        assert_eq!(s.profiles(Some(&a)).await.unwrap().len(), 1, "a project narrows it");
    }

    #[tokio::test]
    async fn profiles_move_between_projects_and_out_of_them() {
        let s = store().await;
        let a = s.create_project("Shops", "").await.unwrap();
        let b = s.create_project("Ads", "").await.unwrap();
        let id = s.upsert_profile(&blank(&a, "etsy")).await.unwrap();

        assert_eq!(s.move_profiles(&[id.clone()], Some(&b)).await.unwrap(), 1);
        assert_eq!(s.profile(&id).await.unwrap().unwrap().project_id, Some(b.clone()));

        assert_eq!(s.move_profiles(&[id.clone()], None).await.unwrap(), 1);
        assert_eq!(s.profile(&id).await.unwrap().unwrap().project_id, None);
        // Out of every project is still in the Profiles list.
        assert_eq!(s.profiles(None).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_restored_profile_whose_project_went_away_lands_in_no_project() {
        let s = store().await;
        let project = s.default_project().await.unwrap();
        let id = s.upsert_profile(&blank(&project, "warmed")).await.unwrap();

        s.delete_profile(&id).await.unwrap();
        s.delete_project(&project).await.unwrap();
        s.restore_profile(&id).await.unwrap();

        // Not into a project nothing lists, which is the invisible state
        // reached from the other direction.
        let back = s.profile(&id).await.unwrap().unwrap();
        assert_eq!(back.project_id, None);
        assert_eq!(s.profiles(None).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn the_trash_gives_a_profile_back_intact() {
        let s = store().await;
        let project = s.default_project().await.unwrap();
        let mut p = blank(&project, "warmed account");
        p.tags = vec!["de".into()];
        p.id = s.upsert_profile(&p).await.unwrap();
        let seed = s.profile(&p.id).await.unwrap().unwrap().fp_seed;

        s.delete_profile(&p.id).await.unwrap();
        assert_eq!(s.deleted_profiles().await.unwrap().len(), 1);

        s.restore_profile(&p.id).await.unwrap();
        let back = s.profile(&p.id).await.unwrap().unwrap();
        // The point of a trash rather than a delete: what comes back is the
        // same machine, not a new profile with the same name.
        assert_eq!(back.fp_seed, seed);
        assert_eq!(back.tags, vec!["de".to_string()]);
        assert!(s.deleted_profiles().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn purging_takes_the_browser_data_with_it() {
        let s = store().await;
        let project = s.default_project().await.unwrap();
        let id = s.upsert_profile(&blank(&project, "gone")).await.unwrap();

        let dir = std::env::temp_dir().join(format!("fury-purge-{id}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Cookies"), b"secrets").unwrap();

        s.delete_profile(&id).await.unwrap();
        s.purge_profile(&id, &dir).await.unwrap();

        assert!(!s.deleted_profile_exists(&id).await.unwrap());
        // Leaving a cookie jar behind for a profile the operator believes they
        // destroyed is the opposite of what emptying a trash means.
        assert!(!dir.exists(), "the profile directory survived the purge");
    }

    #[tokio::test]
    async fn purge_refuses_a_profile_that_is_not_in_the_trash() {
        let s = store().await;
        let project = s.default_project().await.unwrap();
        let id = s.upsert_profile(&blank(&project, "live")).await.unwrap();
        let dir = std::env::temp_dir().join(format!("fury-nopurge-{id}"));

        s.purge_profile(&id, &dir).await.unwrap();
        // Still there: purge only ever touches rows a delete already hid, so a
        // stray call cannot destroy something in use.
        assert!(s.profile(&id).await.unwrap().is_some());
    }

    #[test]
    fn the_payload_the_profile_dialog_sends_deserialises() {
        // This is the exact JSON desktop/src/components/ProfileDialog.tsx builds,
        // and until 02.08.2026 it was rejected: `proxy` was a required full
        // Proxy, the dialog sent `{"id": "..."}`, and serde answered
        // `missing field \`name\`` — naming a field the person had filled in on
        // another tab. Creating a profile with a proxy from the dialog had
        // therefore never once worked, and nothing here noticed, because every
        // test built a Profile in Rust where the compiler fills the struct.
        //
        // So this test speaks JSON. It is the only kind that could have caught
        // it.
        let payload = serde_json::json!({
            "id": "",
            "project_id": null,
            "name": "Etsy FR",
            "notes": "",
            "tags": [],
            "persona_id": "win11-iris-xe-1920x1080",
            "fp_seed": 0,
            "proxy_id": "px-1",
            "timezone": null,
            "languages": null,
            "start_urls": [],
            "last_opened_at": null
        });
        let p: Profile = serde_json::from_value(payload).expect("the dialog's payload must parse");
        assert_eq!(p.proxy_id.as_deref(), Some("px-1"));
        assert!(p.proxy.is_none(), "the write path carries a reference, not a copy");
    }

    #[test]
    fn a_profile_read_back_can_be_written_back() {
        // The round trip an edit performs: load, change a field, save. It has to
        // survive serialisation both ways, or editing an existing profile fails
        // the same way creating one did.
        let payload = serde_json::json!({
            "id": "p1", "project_id": null, "name": "n", "notes": "", "tags": [],
            "persona_id": "win11-iris-xe-1920x1080", "fp_seed": 7,
            "proxy_id": "px-9",
            "proxy": {
                "id": "px-9", "name": "px", "kind": "socks5", "host": "h", "port": 1,
                "username": null, "password": null, "last_country": null, "last_ip": null,
                "last_timezone": null, "last_location": null,
                "rotate_url": null, "checker_url": null
            },
            "timezone": null, "languages": null, "start_urls": [], "last_opened_at": null
        });
        let p: Profile = serde_json::from_value(payload).expect("a read-back profile must parse");
        let again: Profile = serde_json::from_value(serde_json::to_value(&p).unwrap())
            .expect("and must survive being sent straight back");
        // The reference wins, so saving cannot rewrite the proxy it points at.
        assert_eq!(again.proxy_id.as_deref(), Some("px-9"));
    }

    #[tokio::test]
    async fn proxy_urls_carry_credentials_when_there_are_any() {
        let anon = Proxy {
            id: String::new(),
            name: String::new(),
            kind: "socks5".into(),
            host: "h".into(),
            port: 1080,
            username: None,
            password: None,
            last_country: None,
            last_ip: None,
            last_timezone: None,
            last_location: None,
            rotate_url: None,
            checker_url: None,
        };
        assert_eq!(anon.url(), "socks5://h:1080");

        let auth = Proxy {
            username: Some("bob".into()),
            password: Some("s3cr3t".into()),
            ..anon
        };
        assert_eq!(auth.url(), "socks5://bob:s3cr3t@h:1080");
    }

    /// The keychain refused (or the key is another machine's): the password
    /// reads back blank, the form sends that blank back on save, and the
    /// stored one must survive it (tester, 15.10.2026).
    #[tokio::test]
    async fn saving_a_proxy_whose_password_cannot_be_opened_keeps_it() {
        let s = store().await;
        let proxy = Proxy {
            id: String::new(),
            name: "de-1".into(),
            kind: "socks5".into(),
            host: "h".into(),
            port: 1080,
            username: Some("bob".into()),
            password: Some("s3cr3t".into()),
            last_country: None,
            last_ip: None,
            last_timezone: None,
            last_location: None,
            rotate_url: Some("https://api.example/rotate?key=k".into()),
            checker_url: None,
        };
        let id = s.upsert_proxy(&proxy).await.unwrap();
        assert!(s.unreadable_proxies().await.unwrap().is_empty());

        for vault in [crate::vault::Vault::for_tests_without_key(), crate::vault::Vault::for_tests([9u8; 32])] {
            let locked = Store { pool: s.pool.clone(), vault: std::sync::Arc::new(vault) };
            let shown = locked.proxies().await.unwrap().remove(0);
            assert_eq!(shown.password.as_deref(), Some(""), "it reads back blank");
            assert_eq!(locked.unreadable_proxies().await.unwrap(), vec![shown.name.clone()]);
            // What the form sends back: everything as shown, the blank as none.
            locked
                .upsert_proxy(&Proxy { id: id.clone(), name: "de-1 renamed".into(), password: None, rotate_url: Some(String::new()), ..shown })
                .await
                .unwrap();
        }

        let back = s.proxies().await.unwrap().remove(0);
        assert_eq!(back.name, "de-1 renamed", "the rest of the edit was saved");
        assert_eq!(back.password.as_deref(), Some("s3cr3t"));
        assert_eq!(back.rotate_url.as_deref(), Some("https://api.example/rotate?key=k"));

        // With the key at hand, clearing is still clearing.
        s.upsert_proxy(&Proxy { password: None, ..back }).await.unwrap();
        assert_eq!(s.proxies().await.unwrap()[0].password, None);
    }

    #[tokio::test]
    async fn three_way_subscription_diff_preserves_bound_orphaned_nodes_and_enforces_unique_ip() {
        let s = store().await;
        let project = s.default_project().await.unwrap();
        let mut p1 = blank(&project, "p1");
        p1.kernel_id = Some("camoufox-159".into());
        let p1_id = s.upsert_profile(&p1).await.unwrap();
        let p2_id = s.upsert_profile(&blank(&project, "p2")).await.unwrap();
        assert_eq!(s.profile(&p1_id).await.unwrap().unwrap().kernel_id.as_deref(), Some("camoufox-159"));

        let sub_id = s
            .upsert_subscription(None, "AirportA", "https://example.com/sub", Some("clash"), 60)
            .await
            .unwrap();

        let mk_node = |uid: &str, name: &str| crate::net_gateway::ParsedGatewayNode {
            node_uid: uid.into(),
            subscription_id: sub_id.clone(),
            name: name.into(),
            protocol: "hy2".into(),
            server: "1.2.3.4".into(),
            port: 443,
            outbound: serde_json::json!({ "type": "hysteria2", "server": "1.2.3.4", "server_port": 443 }),
            status: "active".into(),
            latency_ms: None,
            exit_ip: String::new(),
            exit_country: String::new(),
            exit_country_code: String::new(),
            exit_city: String::new(),
            exit_timezone: String::new(),
            udp_supported: true,
        };

        let (a, u, r, o) = s
            .sync_subscription_nodes(&sub_id, &[mk_node("u1", "JP-1"), mk_node("u2", "SG-2")])
            .await
            .unwrap();
        assert_eq!((a, u, r, o), (2, 0, 0, 0));

        let nodes = s.subscription_nodes(Some(&sub_id)).await.unwrap();
        let u1_id = nodes.iter().find(|n| n.node_uid == "u1").unwrap().id.clone();

        // Bind p1 strictly to u1
        s.upsert_gateway_binding(&ProfileGatewayBindingRow {
            profile_id: p1_id.clone(),
            mode: "direct_node".into(),
            primary_node_id: Some(u1_id.clone()),
            landing_node_id: None,
            landing_proxy_id: None,
            routing_policy: "bypass_cn".into(),
            bypass_domains: vec!["local.lan".into()],
            expected_ip: Some("203.0.113.5".into()),
            expected_country: Some("JP".into()),
            strict_unique_ip: true,
            check_ip_change: true,
            check_country_change: true,
            auto_trip_on_drift: true,
            updated_at: String::new(),
        })
        .await
        .unwrap();

        assert_eq!(
            s.find_unique_ip_conflict(&p2_id, Some("203.0.113.5"), Some(&u1_id))
                .await
                .unwrap()
                .as_deref(),
            Some("p1")
        );

        // Next sync drops u1 & u2, adds u3 -> u1 stays orphaned because p1 uses it; u2 is deleted.
        let (a, u, r, o) = s
            .sync_subscription_nodes(&sub_id, &[mk_node("u3", "US-3")])
            .await
            .unwrap();
        assert_eq!((a, u, r, o), (1, 0, 1, 1));
        let after = s.subscription_nodes(Some(&sub_id)).await.unwrap();
        let orphan = after.iter().find(|n| n.node_uid == "u1").unwrap();
        assert!(orphan.is_orphaned);
        assert_eq!(orphan.status, "orphaned");
        assert!(after.iter().all(|n| n.node_uid != "u2"));
    }

    #[tokio::test]
    async fn update_subscription_node_and_probe_status_preserve_bindings() {
        let s = store().await;
        let project = s.default_project().await.unwrap();
        let p_id = s.upsert_profile(&blank(&project, "p-edit")).await.unwrap();

        let ids = s
            .upsert_manual_nodes(&[crate::net_gateway::ParsedGatewayNode {
                node_uid: "manual-socks-1".into(),
                subscription_id: String::new(),
                name: "Old Node".into(),
                protocol: "socks".into(),
                server: "10.0.0.1".into(),
                port: 1080,
                outbound: serde_json::json!({
                    "type": "socks",
                    "server": "10.0.0.1",
                    "server_port": 1080,
                    "username": "u1",
                    "password": "p1"
                }),
                status: "active".into(),
                latency_ms: None,
                exit_ip: String::new(),
                exit_country: String::new(),
                exit_country_code: String::new(),
                exit_city: String::new(),
                exit_timezone: String::new(),
                udp_supported: true,
            }])
            .await
            .unwrap();
        let node_id = ids[0].clone();

        s.upsert_gateway_binding(&ProfileGatewayBindingRow {
            profile_id: p_id.clone(),
            mode: "direct_node".into(),
            primary_node_id: Some(node_id.clone()),
            landing_node_id: None,
            landing_proxy_id: None,
            routing_policy: "strict_global".into(),
            bypass_domains: vec![],
            expected_ip: None,
            expected_country: None,
            strict_unique_ip: false,
            check_ip_change: true,
            check_country_change: true,
            auto_trip_on_drift: true,
            updated_at: String::new(),
        })
        .await
        .unwrap();

        let updated = s
            .update_subscription_node(
                &node_id,
                "Edited Node",
                "socks",
                "203.0.113.20",
                10808,
                r#"{"type":"socks","server":"203.0.113.20","server_port":10808,"username":"u2","password":"p2"}"#,
            )
            .await
            .unwrap();
        assert_eq!(updated.id, node_id);
        assert_eq!(updated.name, "Edited Node");
        assert_eq!(updated.server, "203.0.113.20");
        assert_eq!(updated.port, 10808);
        assert_eq!(
            s.get_gateway_binding(&p_id).await.unwrap().unwrap().primary_node_id.as_deref(),
            Some(node_id.as_str())
        );

        s.update_node_probe_results(&[crate::net_gateway::GatewayProbeResult {
            node_uid: "manual-socks-1".into(),
            success: true,
            error: String::new(),
            latency_ms: 145,
            exit_profile: Some(crate::net_gateway::GatewayExitProfile {
                ip: "203.0.113.20".into(),
                country: "Japan".into(),
                country_code: "JP".into(),
                city: "Tokyo".into(),
                timezone: "Asia/Tokyo".into(),
                isp: String::new(),
                asn: String::new(),
                ip_type: String::new(),
                lat: None,
                lon: None,
            }),
            udp_supported: true,
        }])
        .await
        .unwrap();

        let probed = s.subscription_node(&node_id).await.unwrap().unwrap();
        assert_eq!(probed.status, "healthy");
        assert_eq!(probed.latency_ms, Some(145));
        assert_eq!(probed.country_code.as_deref(), Some("JP"));

        s.update_node_probe_results(&[crate::net_gateway::GatewayProbeResult {
            node_uid: "manual-socks-1".into(),
            success: false,
            error: "timeout".into(),
            latency_ms: 0,
            exit_profile: None,
            udp_supported: false,
        }])
        .await
        .unwrap();
        let failed = s.subscription_node(&node_id).await.unwrap().unwrap();
        assert_eq!(failed.status, "failed");
        assert_eq!(failed.latency_ms, None);
    }
}
