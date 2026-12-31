//! Archive transport options shared by installation entry points. Parsing this
//! grammar needs no server, provider credentials, database, or storage access.

/// Archived full-snapshot transport. This does not select a store profile.
#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveCodec {
    Plain,
    Zstd,
}

/// Explicit opt-in; omitting it preserves the selected store profile's default.
#[derive(clap::Args, Debug, Clone, Default)]
pub struct ArchiveOptions {
    /// Local full-archive compression. Recovery and rollback images must
    /// understand this codec; local Raft checkpoints stay unchanged.
    #[arg(long, value_enum, env = "AGENTD_ARCHIVE_ENCODING")]
    pub archive_encoding: Option<ArchiveCodec>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{CommandFactory, Parser};
    #[derive(Parser)]
    struct Entry {
        #[command(flatten)]
        args: ArchiveOptions,
    }
    #[test]
    fn archive_codec_grammar_is_opt_in_and_rejects_unknown_values() {
        assert_eq!(
            Entry::try_parse_from(["all-in-one"])
                .unwrap()
                .args
                .archive_encoding,
            None
        );
        for (value, codec) in [("plain", ArchiveCodec::Plain), ("zstd", ArchiveCodec::Zstd)] {
            assert_eq!(
                Entry::try_parse_from(["all-in-one", "--archive-encoding", value])
                    .unwrap()
                    .args
                    .archive_encoding,
                Some(codec)
            );
        }
        assert!(
            Entry::try_parse_from(["all-in-one", "--archive-encoding", "unsupported"]).is_err()
        );
    }
    #[test]
    fn archive_codec_environment_uses_the_same_argument_without_global_mutation() {
        let command = Entry::command();
        let flag = command
            .get_arguments()
            .find(|arg| arg.get_id() == "archive_encoding")
            .unwrap();
        assert_eq!(
            flag.get_env(),
            Some(std::ffi::OsStr::new("AGENTD_ARCHIVE_ENCODING"))
        );
    }
}
