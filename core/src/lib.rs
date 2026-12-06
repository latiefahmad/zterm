//! zterm-core — inti bersama Zterm untuk macOS (Swift) dan Windows (C#).
//!
//! Diekspor lewat UniFFI. Modul:
//! - [`model`]  : struktur data (Host, AuthMethod, ...)
//! - [`vault`]  : penyimpanan terenkripsi (Argon2id + XChaCha20-Poly1305)
//! - [`crypto`] : primitif enkripsi & format file

mod admin;
mod ai_chat;
mod ai_context;
mod backup;
mod changelog;
mod chat_archive;
mod crypto;
mod db;
mod docker;
mod error;
mod google;
mod import;
mod keys;
mod model;
mod proxy;
mod remote_run;
mod server_info;
mod sftp;
mod ssh;
mod stack;
mod team;
mod vault;

pub use admin::{cron_describe, cron_valid, AdminSystem, CronJob, CronLine, LogChunk, LogSource, ServerProcess, ServerAdmin, ServiceUnit};
pub use ai_chat::{ai_chat_stream, AiStreamSink, ChatMessage};
pub use ai_context::{prepare_ai_context, AiContext};
pub use backup::{backup_database, backup_extension, backup_supported, drive_upload_backup, restore_database, BackupResult};
pub use changelog::{changelog, ChangelogItem, ChangelogRelease, ChangelogSection};
pub use chat_archive::{chat_export_name, chat_title, ChatArchive, ChatConversation, ChatDevice, ChatEntry, ChatList, ChatSaveResult};
pub use error::CoreError;
pub use google::{google_client_id, google_redirect_uri, google_scheme, GoogleAccount, GoogleSession, GoogleSignIn};
pub use import::{import_detect, import_parse, ImportFormat, ImportReport, ImportScan, ImportedHost};
pub use docker::{ComposeProject, DockerClient, DockerContainer, DockerDetail, DockerImage, DockerInfo, DockerNetwork, DockerPort, DockerStat, DockerVolume};
pub use db::{DbFilter, DbSession, DbTable, QueryResult};
pub use model::{AiSettingsView, AuthMethod, DbConnection, DbEngine, EnvVar, ForwardKind, Host, HostProxy, PortForward, ProxyKind, SessionLog, Snippet, SshKey, SyncOutcome};
pub use proxy::proxy_stdio;
pub use remote_run::{run_remote, RemoteRun};
pub use server_info::{DiskInfo, ServerInfo, ServerMonitor, ServerSample};
pub use sftp::{RemoteEntry, SftpClient, TransferProgress};
pub use ssh::{forget_known_host, SshTarget};
pub use stack::{LocalStack, StackComponent, StackService, StackSettings, StackState};
pub use team::{MemberStatus, TeamInfo, TeamInvite, TeamMember, TeamStatus};
pub use vault::{Vault, vault_exists};

uniffi::setup_scaffolding!();

/// Versi core, ditampilkan di Settings / About.
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}
