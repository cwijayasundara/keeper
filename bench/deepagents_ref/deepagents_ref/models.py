"""Chat models for the Python reference: deterministic mock + real Fireworks.

The mock is a LangChain `BaseChatModel`, so Deep Agents drives it exactly like a real
provider (same graph, same middleware, zero network). The real model is Fireworks
`deepseek-v4p1-flash-1214`, the same default model Keeper uses.
"""
from __future__ import annotations

import os
from typing import Any

from langchain_core.language_models.chat_models import BaseChatModel
from langchain_core.messages import AIMessage, BaseMessage
from langchain_core.outputs import ChatGeneration, ChatResult

DEFAULT_FIREWORKS_MODEL = "accounts/fireworks/models/deepseek-v4p1-flash-1214"
DEFAULT_FIREWORKS_BASE = "https://api.fireworks.ai/inference/v1"


class MockChatModel(BaseChatModel):
    """Deterministic zero-network chat model for harness-overhead measurement."""

    model_name: str = "mock"

    @property
    def _llm_type(self) -> str:
        return "mock"

    def bind_tools(self, tools: Any, **kwargs: Any) -> "MockChatModel":
        return self

    def _generate(self, messages: list[BaseMessage], stop: Any = None, run_manager: Any = None, **kwargs: Any) -> ChatResult:
        last = messages[-1].content if messages else ""
        text = last if isinstance(last, str) and last else "ok"
        msg = AIMessage(
            content="ok",
            usage_metadata={"input_tokens": 8, "output_tokens": 1, "total_tokens": 9},
        )
        return ChatResult(generations=[ChatGeneration(message=msg)])

    async def _agenerate(self, messages: list[BaseMessage], stop: Any = None, run_manager: Any = None, **kwargs: Any) -> ChatResult:
        return self._generate(messages, stop, run_manager, **kwargs)


def _load_dotenv() -> None:
    """Read FIREWORKS_API_KEY from ./.env if not already in the environment."""
    if os.environ.get("FIREWORKS_API_KEY"):
        return
    env = os.path.join(os.getcwd(), ".env")
    if os.path.exists(env):
        for line in open(env, encoding="utf-8"):
            key, _, val = line.strip().partition("=")
            if key == "FIREWORKS_API_KEY" and val:
                os.environ["FIREWORKS_API_KEY"] = val.strip().strip('"').strip("'")


def create_chat_model(provider: str, model: str | None = None) -> BaseChatModel:
    if provider == "mock":
        return MockChatModel()
    if provider == "fireworks":
        _load_dotenv()
        key = os.environ.get("FIREWORKS_API_KEY", "")
        if not key:
            raise SystemExit("FIREWORKS_API_KEY is required for --provider fireworks")
        from langchain_fireworks import ChatFireworks

        base = os.environ.get("KEEPER_BASE_URL")
        # Match Keeper's provider request as closely as the client allows: no explicit
        # temperature (provider default, as rig sends), and streaming (rig streams).
        kwargs: dict[str, Any] = dict(
            model=model or DEFAULT_FIREWORKS_MODEL,
            fireworks_api_key=key,
            streaming=True,
            max_retries=2,
            timeout=60,
        )
        if base:
            kwargs["fireworks_api_base"] = base.rstrip("/")
        return ChatFireworks(**kwargs)
    raise SystemExit(f"unknown provider: {provider}")
