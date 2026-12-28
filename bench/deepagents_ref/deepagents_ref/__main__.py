"""CLI: python -m deepagents_ref serve --port 8810 --data-dir ./data --provider mock --workers 4"""
from __future__ import annotations

import argparse
import sys

from .agent import DeepAgentHarness
from .api import app_factory
from .db import Store
from .models import DEFAULT_FIREWORKS_MODEL, create_chat_model
from .worker import Runtime
from .worker_mt import ThreadedRuntime


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(prog="deepagents_ref")
    sub = p.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("serve")
    s.add_argument("--addr", default="127.0.0.1")
    s.add_argument("--port", type=int, default=8810)
    s.add_argument("--data-dir", default="./data-deepagents")
    s.add_argument("--provider", choices=["mock", "fireworks"], default="mock")
    s.add_argument("--model", default=None)
    s.add_argument("--workers", type=int, default=4)
    s.add_argument("--executor", choices=["threads", "asyncio"], default="threads",
                   help="worker model: OS threads (default; multithreaded, parallel on free-threaded 3.15) or the single-loop asyncio workers")
    args = p.parse_args(argv)

    if args.cmd != "serve":
        return 2
    store = Store(f"{args.data_dir}/keeper.db")
    model = create_chat_model(args.provider, args.model)
    model_name = args.model or (DEFAULT_FIREWORKS_MODEL if args.provider == "fireworks" else "mock")
    if args.executor == "threads":
        runtime = ThreadedRuntime(
            store, lambda: create_chat_model(args.provider, args.model), model_name,
            workers=args.workers, data_dir=args.data_dir,
        )
    else:
        harness = DeepAgentHarness(model)
        runtime = Runtime(store, harness, workers=args.workers)
    app = app_factory(store, runtime, model, model_name, args.data_dir)

    import uvicorn

    uvicorn.run(app, host=args.addr, port=args.port, log_level="warning", access_log=False)
    return 0


if __name__ == "__main__":
    sys.exit(main())
