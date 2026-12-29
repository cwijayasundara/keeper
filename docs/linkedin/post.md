The most useful thing my AI agent does is nothing.

It wakes up. Looks around. Decides nothing is worth your time. Goes back to sleep.

Getting that right took a lot more engineering than getting it to talk. So I built the whole thing, broke it on purpose, and wrote down what I learned.

Here's the build, as the agent might log it:

🌅 WAKE. I read the best published advice from LangChain and Anthropic on persistent, proactive and always-on agents, and combined it into one design.

🦀 BUILD. I wrote it in Rust, from the inbox to the timers to the crash recovery. Then I built part of it again in Python on LangChain's Deep Agents, to see what a framework really gives you.

💥 CRASH. I killed both mid-conversation. Rust picked up all 20 conversations. My Python version left 4 stuck. That gap was my code, not Deep Agents.

📈 LOAD. 1,024 model calls at once, with a simulated model:
→ Rust, one process: 556 runs a second, 182 MB
→ Deep Agents, one process: 155 runs a second, 430 MB
→ Deep Agents, four processes: 527 runs a second, 962 MB

🔒 CONTAIN. I put the agent's commands inside NVIDIA OpenShell. My tests were green. The real thing failed three different ways. Fixed, and now tested against the real thing.

🔍 DOUBT. I had another AI model audit my first draft. Several of my favourite claims didn't survive. They're gone.

😴 SLEEP. Until something matters.

What surprised me most: below about 64 calls at once, Rust or Python barely matters. What matters is what wakes your agent, what it remembers, and what it's allowed to do.

The model is the easy part. The plumbing is the product.

The full white paper has the design, the diagrams, the numbers and everything that went wrong 👇
[article link]

What's the one thing you'd trust an agent to do while you sleep?

#AIAgents #Rust #LangChain #OpenShell #SoftwareArchitecture
