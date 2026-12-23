# Keep extracted statistics, not transcripts

We want years of history, but agents delete their transcripts: Claude Code removes them after 30 days by default. We extract the statistics and keep only those, rather than raising the agent's retention limit or archiving the transcripts, because either would take roughly 20 to 30 GB a year at the rate measured in December 2026 and keep full conversation text on disk.

## Consequences

- Whatever is not extracted before a transcript is deleted is lost for good, so what the history records has to be chosen up front.
- Extraction has to run more often than the agent's retention period.
