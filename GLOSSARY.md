# Agent Stats

Long-term usage statistics for coding agents: how much was used, for how long, at what estimated cost, and on which projects.

## Language

### Where the numbers come from

**Agent**:
A coding assistant program whose usage is recorded, such as Claude Code or OpenCode.
_Avoid_: Tool, provider, source

**Transcript**:
An agent's own stored record of its sessions. It belongs to the agent, which may delete it at any time.
_Avoid_: Log, session file

**Extraction**:
Reading transcripts and adding their statistics to the history.
_Avoid_: Import, sync

**History**:
The permanent monthly totals extracted from transcripts. It outlives them and holds no conversation text.
_Avoid_: Archive, cache

**Monthly total**:
The statistics of one calendar month, overall and per project. The current month's total covers the month so far.
_Avoid_: Snapshot, period

**Report**:
The page that shows the history.
_Avoid_: Dashboard

### What is counted

**Session**:
One conversation with an agent in which it replied at least once, including the work of its subagents. It counts in every month it was active.
_Avoid_: Conversation, chat, thread

**Subagent**:
A helper that a session starts. It is part of that session, never a session of its own.
_Avoid_: Child session, sidechain

**Project**:
The git repository a session started in, with its worktrees and subfolders merged into it. Outside git, the folder the session started in. All sessions started in temporary folders share one project.
_Avoid_: Repo, workspace, directory

**Active hours**:
Time in which at least one session was working, counted once however many ran together. Pauses longer than 15 minutes don't count. Projects and agents follow the same rule separately, so they can add up to more than the month.
_Avoid_: Time spent, session hours

**Token usage**:
The input, output and cache-write tokens of all responses, without cache reads.
_Avoid_: Total tokens

**Cache reads**:
Tokens of earlier context that a model read again. Always shown apart from token usage.
_Avoid_: Cached tokens

**Estimated cost**:
What the tokens would cost at the API list price on the day of use. It is not what a subscription costs. Models that run on your own computer cost nothing.
_Avoid_: Spend, bill
