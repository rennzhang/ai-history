# Reading windows

- `--turns N` selects the last N user turns and their replies. `--tail N` counts individual messages. `--turn N` selects one absolute turn from the outline.
- Start with an outline. Apply `--budget` or `--max-chars` only when reading the body. To inspect a shortened answer, request the specific turn with `--full`.
- In JSON Lines, keep diagnostic records separate from conversation records. Check omitted turns and message truncation before concluding that something never happened.
- A search with no matches may exit successfully. Broaden the date window or check the working directory before expanding to other projects. An ambiguous ID needs a longer prefix. Use `ai-history doctor --format json` to diagnose missing roots.
- If a user asks for the outcome of an old task, cite the relevant turns in prose and distinguish reported results from independently verified state.
