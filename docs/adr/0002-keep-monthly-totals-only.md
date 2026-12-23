# Keep monthly totals only

The history stores one set of totals per month, overall and per project, because the report only shows months. We considered keeping one small record per response instead (about 87,000 per 90 days, an estimated 50 MB a year), which would have allowed later corrections and finer views.

## Consequences

- A month can be recomputed only while its transcripts still exist. After that it is frozen, including its cost and its active hours.
- A run must not overwrite a month once some of its transcripts are gone, because the month would look smaller than it was.
- Daily or weekly views can't be added for past months.
- A session that crosses into another month counts in both, so adding months together slightly overcounts sessions.
- The active hours of two agents can't be merged for a frozen month, because how much they overlapped is no longer known. The history therefore also stores the active hours of all agents together. All other totals can be added up from the agents.
