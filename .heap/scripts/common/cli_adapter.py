"""Helpers for heap's built-in AI platform integrations.

The shared task and workflow scripts can also be called directly by a
project-local integration; this module only describes the built-in platforms.
"""

from __future__ import annotations

import os
import re
from dataclasses import dataclass
from pathlib import Path
from typing import ClassVar, Literal

Platform = Literal["claude", "codex", "copilot", "opencode", "dsh", "omp"]


@dataclass
class CLIAdapter:
    """Adapter for one of the built-in AI coding tools."""

    platform: Platform

    # OpenCode has a built-in plan agent whose name cannot be overridden.
    _AGENT_NAME_MAP: ClassVar[dict[Platform, dict[str, str]]] = {
        "claude": {},
        "opencode": {"plan": "heap-plan"},
    }

    def get_agent_name(self, agent: str) -> str:
        """Return the platform-specific name for an agent."""
        return self._AGENT_NAME_MAP.get(self.platform, {}).get(agent, agent)

    @property
    def config_dir_name(self) -> str:
        """Return the platform's configuration directory relative to the project."""
        if self.platform == "opencode":
            return ".opencode"
        elif self.platform == "codex":
            return ".codex"
        elif self.platform == "copilot":
            return ".github/copilot"
        elif self.platform == "dsh":
            return ".dsh"
        elif self.platform == "omp":
            return ".omp"
        return ".claude"

    def get_config_dir(self, project_root: Path) -> Path:
        """Return the platform's configuration directory."""
        return project_root / self.config_dir_name

    def get_agent_path(self, agent: str, project_root: Path) -> Path:
        """Return the platform's agent definition path."""
        mapped_name = self.get_agent_name(agent)
        if self.platform == "codex":
            return self.get_config_dir(project_root) / "agents" / f"{mapped_name}.toml"
        if self.platform == "copilot":
            return project_root / ".github" / "agents" / f"{mapped_name}.agent.md"
        if self.platform == "dsh":
            raise ValueError("DeepSeek Harness uses workflow skills instead of agent files.")
        return self.get_config_dir(project_root) / "agents" / f"{mapped_name}.md"

    def get_commands_path(self, project_root: Path, *parts: str) -> Path:
        """Return a platform's command directory or the requested entry."""
        if self.platform == "omp":
            commands_dir = self.get_config_dir(project_root) / "commands"
            if not parts:
                return commands_dir
            if len(parts) >= 2 and parts[0] in ("heap", "trellis"):
                filename = parts[-1].removesuffix(".md")
                return commands_dir / f"heap-{filename}.md"
            return commands_dir / Path(*parts)

        if self.platform == "copilot":
            prompts_dir = project_root / ".github" / "prompts"
            if not parts:
                return prompts_dir
            if len(parts) >= 2 and parts[0] in ("heap", "trellis"):
                filename = parts[-1].removesuffix(".md")
                return prompts_dir / f"heap-{filename}.prompt.md"
            return prompts_dir / Path(*parts)

        if self.platform == "dsh":
            if not parts:
                return project_root / ".dsh" / "skills"
            if len(parts) >= 2 and parts[0] in ("heap", "trellis"):
                return project_root / self.get_trellis_command_path(parts[-1].removesuffix(".md"))
            return project_root / ".dsh" / "skills" / Path(*parts)

        if not parts:
            return self.get_config_dir(project_root) / "commands"
        if parts and parts[0] == "trellis":
            parts = ("heap", *parts[1:])
        return self.get_config_dir(project_root) / "commands" / Path(*parts)

    def get_trellis_command_path(self, name: str) -> str:
        """Return the relative path of a heap command or skill."""
        if self.platform == "claude":
            return f".claude/commands/heap/{name}.md"
        elif self.platform == "codex":
            return f".agents/skills/heap-{name}/SKILL.md"
        elif self.platform == "copilot":
            return f".github/prompts/heap-{name}.prompt.md"
        elif self.platform == "dsh":
            root = ".dsh/skills" if name in ("start", "continue", "finish-work") else ".agents/skills"
            return f"{root}/heap-{name}/SKILL.md"
        elif self.platform == "omp":
            return f".omp/commands/heap-{name}.md"
        return f"{self.config_dir_name}/commands/heap/{name}.md"

    def get_non_interactive_env(self) -> dict[str, str]:
        """Return environment variables for the platform's non-interactive mode."""
        if self.platform == "opencode":
            return {"OPENCODE_NON_INTERACTIVE": "1"}
        elif self.platform == "codex":
            return {"CODEX_NON_INTERACTIVE": "1"}
        elif self.platform == "claude":
            return {"CLAUDE_NON_INTERACTIVE": "1"}
        elif self.platform == "copilot":
            return {}
        return {}

    def build_run_command(
        self,
        agent: str,
        prompt: str,
        session_id: str | None = None,
        skip_permissions: bool = True,
        verbose: bool = True,
        json_output: bool = True,
    ) -> list[str]:
        """Build a supported CLI agent command."""
        mapped_agent = self.get_agent_name(agent)
        if self.platform == "opencode":
            cmd = ["opencode", "run", "--agent", mapped_agent]
            if json_output:
                cmd.extend(["--format", "json"])
            if verbose:
                cmd.extend(["--log-level", "DEBUG", "--print-logs"])
            cmd.append(prompt)
        elif self.platform == "codex":
            cmd = ["codex", "exec", prompt]
        elif self.platform == "copilot":
            raise ValueError("GitHub Copilot is IDE-only; CLI agent run is not supported.")
        elif self.platform == "omp":
            raise ValueError("OMP uses native task tool for agent runs; CLI agent run is not supported.")
        elif self.platform == "dsh":
            raise ValueError("DeepSeek Harness uses workflow skills; CLI agent run is not supported.")
        else:
            cmd = ["claude", "-p", "--agent", mapped_agent]
            if session_id:
                cmd.extend(["--session-id", session_id])
            if skip_permissions:
                cmd.append("--dangerously-skip-permissions")
            if json_output:
                cmd.extend(["--output-format", "stream-json"])
            if verbose:
                cmd.append("--verbose")
            cmd.append(prompt)
        return cmd

    def build_resume_command(self, session_id: str) -> list[str]:
        """Build a supported CLI session resume command."""
        if self.platform == "opencode":
            return ["opencode", "run", "--session", session_id]
        elif self.platform == "codex":
            return ["codex", "resume", session_id]
        elif self.platform == "copilot":
            raise ValueError("GitHub Copilot is IDE-only; CLI resume is not supported.")
        elif self.platform == "omp":
            raise ValueError("OMP uses native task tool for agent runs; CLI resume is not supported.")
        elif self.platform == "dsh":
            raise ValueError("DeepSeek Harness uses workflow skills; CLI resume is not supported.")
        return ["claude", "--resume", session_id]

    def get_resume_command_str(self, session_id: str, cwd: str | None = None) -> str:
        """Return a human-readable resume command."""
        cmd_str = " ".join(self.build_resume_command(session_id))
        if cwd:
            return f"cd {cwd} && {cmd_str}"
        return cmd_str

    @property
    def is_opencode(self) -> bool:
        """Return whether this adapter is for OpenCode."""
        return self.platform == "opencode"

    @property
    def is_claude(self) -> bool:
        """Return whether this adapter is for Claude Code."""
        return self.platform == "claude"

    @property
    def cli_name(self) -> str:
        """Return the platform's CLI executable name."""
        if self.is_opencode:
            return "opencode"
        elif self.platform == "copilot":
            return "copilot"
        return self.platform

    @property
    def supports_cli_agents(self) -> bool:
        """Return whether agent execution is supported by this adapter."""
        return self.platform in ("claude", "opencode", "codex")

    @property
    def requires_agent_definition_file(self) -> bool:
        """Return whether agent execution needs an explicit definition."""
        return self.platform in ("claude", "opencode")

    @property
    def supports_session_id_on_create(self) -> bool:
        """Return whether session creation accepts a specified ID."""
        return self.platform == "claude"

    def extract_session_id_from_log(self, log_content: str) -> str | None:
        """Extract an OpenCode ``ses_*`` session identifier from logs."""
        match = re.search(r"ses_[a-zA-Z0-9]+", log_content)
        return match.group(0) if match else None


def get_cli_adapter(platform: str = "claude") -> CLIAdapter:
    """Return an adapter for a built-in platform, rejecting unknown names."""
    if platform not in ("claude", "codex", "copilot", "opencode", "dsh", "omp"):
        raise ValueError(f"Unsupported platform: {platform}")
    return CLIAdapter(platform=platform)  # type: ignore[arg-type]


_ALL_PLATFORM_CONFIG_DIRS = (
    ".claude",
    ".codex",
    ".github/copilot",
    ".opencode",
    ".dsh",
    ".omp",
)
"""Built-in config directories; the shared `.agents/skills/` is not one."""


def _has_other_platform_dir(project_root: Path, exclude: set[str]) -> bool:
    """Return whether another built-in platform directory is present."""
    return any(
        (project_root / directory).is_dir()
        for directory in _ALL_PLATFORM_CONFIG_DIRS
        if directory not in exclude
    )


def detect_platform(project_root: Path) -> Platform:
    """Detect a built-in platform; an explicit ``HEAP_PLATFORM`` wins."""
    env_platform = (os.getenv("HEAP_PLATFORM", "").strip() or os.getenv("TRELLIS_PLATFORM", "")).lower()
    if env_platform in ("claude", "codex", "copilot", "opencode", "dsh", "omp"):
        return env_platform  # type: ignore[return-value]

    if (project_root / ".opencode").is_dir():
        return "opencode"
    if (project_root / ".codex").is_dir() and not _has_other_platform_dir(
        project_root, {".codex", ".agents"}
    ):
        return "codex"
    if (project_root / ".github" / "copilot").is_dir():
        return "copilot"
    if (project_root / ".dsh").is_dir():
        return "dsh"
    if (project_root / ".omp").is_dir():
        return "omp"

    # Shared skills alone are a legacy Codex checkout signal; they cannot
    # override an explicit built-in platform's configuration directory.
    agents_skills = project_root / ".agents" / "skills"
    if agents_skills.is_dir() and not _has_other_platform_dir(
        project_root, set()
    ):
        try:
            for entry in agents_skills.iterdir():
                if entry.is_dir() and entry.name.startswith(("heap-", "trellis-")):
                    return "codex"
        except OSError:
            pass
    return "claude"


def get_cli_adapter_auto(project_root: Path) -> CLIAdapter:
    """Return an adapter for the detected built-in platform."""
    return CLIAdapter(platform=detect_platform(project_root))
