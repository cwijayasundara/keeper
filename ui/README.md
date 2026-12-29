# Keeper console

The Next.js web console for Keeper: today's brief, sources, items, runs and settings.

```bash
npm install
npm run dev      # http://localhost:3000
```

It expects the Keeper API at `http://localhost:8787`. To use another address, copy
`.env.local.example` to `.env.local` and set `NEXT_PUBLIC_API_BASE`. See the
[main README](../README.md) for starting the API.
