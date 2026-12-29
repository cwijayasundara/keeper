I built the same always-on agent platform twice — Keeper in Rust, and a compatible reference in Python 3.15 on LangChain Deep Agents — then measured both with the same harness, schema, fixtures and Fireworks model.

What the numbers say:

• Runtime overhead is where Rust wins: 841 vs 235 completed runs/s at 1,000 concurrent sessions (3.6×; 2.0× against Python running on CPython 3.15's free-threaded build with OS threads), 1.4 ms vs 6.2 ms single-session reply, 20 MB vs 127/159 MB idle, 30 ms vs 554/2,347 ms cold start.
• The HTTP layer is close (1.26×), and the update checker polls 4 sources in 98 ms vs 288/263 ms.
• With the real Fireworks model the arms are at parity — and the small Python lead is output tokens, not runtime: Rust's request elicits 45.8 output tokens vs 14.1/11.0, and wall ≈ 507 ms + 4.1 ms × output token. At 1,000 concurrent sessions with 16 workers all three arms finished 1,000/1,000 in 35.8–40.0 s (RSS 144/244/392 MB).
• Tool-selection middleware (LLMToolSelectorMiddleware) removed 97% of the main call's input tokens but tripled latency on a one-step turn (448 → 1,411 ms). An extra model call costs ~27× the prefill it saves — use it for huge tool catalogs, not small ones.

The white paper also has the architecture side by side, the tuning deep dive (SSE fan-out, prompt-cache ordering, compaction trigger, token streaming) and how NVIDIA OpenShell is wired in as the sandbox boundary.

Everything is public and reproducible: github.com/cwijayasundara/keeper

If you run agents today: what does your runtime cost when the model is not the bottleneck?

#Rust #Python #AIAgents #LangChain #DeepAgents #Performance #Benchmarks
