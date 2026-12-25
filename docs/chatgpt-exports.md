# ChatGPT account exports

```sh
agent-lens rebuild --data /path/to/chatgpt-export.zip
agent-lens refresh --data /path/to/chatgpt-export.zip
agent-lens rebuild --data /path/to/extracted-export
agent-lens rebuild --data /path/to/conversations.json
```

No schema migration is needed. Rebuild when switching from agent homes to an
export; refresh atomically replaces the export projection. The index remains
rebuildable from the unchanged export. Refresh currently rereads every chunk;
there is no unchanged-export shortcut.

Observed exports contain a JSON array in `conversations.json`, or numbered
`conversations-NNN.json` files. An empty main array can accompany numbered chunks.
ZIP members can be nested. Shared-conversation summaries, account information,
HTML, file inventories, and attachment blobs are ignored. ZIP members are read
directly without writing paths from the archive to disk.

Conversation objects contain `id` (or `conversation_id`), `title`, Unix-second
`create_time`, optional `default_model_slug`, `current_node`, and a `mapping` of
nodes. Nodes contain `parent` and an optional `message`. Messages contain
`author.role`, `create_time`, and `content` with text `parts` or `text`. Unknown
fields are tolerated and raw message objects are retained in the private index.
Only the ancestry of `current_node` is displayed, oldest first, so alternative
answers do not appear as consecutive replies. Invalid JSON and partial ZIPs fail the refresh and preserve the previous index.
Cycles, missing parent nodes, and missing identities are localized errors: valid
conversations import, previous malformed conversations remain, and pruning is
suppressed until the export is complete. Summary-only objects have no transcript and are ignored.

Text parts are displayed; nontext parts are retained in raw records. Content
without supported text gets a content-type placeholder. No image, audio, or
attachment reconstruction occurs. Token usage, tools, lifecycle completion, and
resumption are not inferred from export timestamps. Ordinary later user replies
remain visible in the same conversation.

Reading and SQL writes overlap through a bounded queue of conversation chunks;
memory scales with chunk size rather than the entire archive. Writes use one
transaction, messages use the existing normalizer, and each selected
conversation is traversed once. Very large individual JSON chunks can still
consume substantial memory. Keep exports private and use a separate index when
trying an export alongside an existing source tree.

## Rebuild verification

A synthetic existing-source benchmark (250 Codex sessions, 5,000 messages) checked
that export detection does not slow normal ingestion. Single local debug runs:

| Importer | Elapsed | Peak resident memory |
| --- | --- | --- |
| Previous implementation | 1.76 s | 25,532 KiB |
| With export and desktop support | 1.70 s | 28,356 KiB |

These are approximate observations, not a statistically significant speedup.
The extra desktop dependencies increase the baseline memory footprint slightly.
No transaction boundary, SQL volume, or rollout parsing behavior changes for
existing agent homes; export recognition adds a directory-entry name scan.
