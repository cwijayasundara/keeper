# Load and crash tests, 29 December 2026

Evidence for chapter 9 of the white paper (`docs/whitepaper/index.html`). Scripts: `bench/audit/`.

| File | Contents |
|---|---|
| `load.jsonl` | One line per load run: workers, throughput, latency, memory, CPU |
| `summary.txt` | The same runs, grouped |
| `idle-cpu.jsonl`, `poll.jsonl` | Idle CPU, and website polling times |
| `behaviour.txt` | Restart, `kill -9` and timer tests |
| `plan.json` | The test plan |
| `fable-ruling.md` | Claude Fable 5.2's review of the previous white paper, which this work replaced |
