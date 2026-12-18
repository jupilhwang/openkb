// openkb plugin for OpenCode: the same recall and session snapshots as the
// Claude Code hooks, routed through `openkb hook --agent opencode`.
// Installed by `openkb install --agent opencode`. Every failure is silent.
// Supports the OpenCode 2 plugin API (`setup`) and the v1 API (`server`).
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const OPENKB_BIN = "__OPENKB_BIN__";
const HOOK_TIMEOUT_MS = 8000;

/** Run `openkb hook` with a Claude-style hook payload; resolves to its stdout. */
function runHook(payload) {
  return new Promise((resolve) => {
    let out = "";
    let child;
    try {
      child = spawn(OPENKB_BIN, ["hook", "--agent", "opencode"], { stdio: ["pipe", "pipe", "ignore"] });
    } catch {
      return resolve("");
    }
    const timer = setTimeout(() => child.kill(), HOOK_TIMEOUT_MS);
    child.stdout.on("data", (d) => (out += d));
    child.on("error", () => {
      clearTimeout(timer);
      resolve("");
    });
    child.on("close", () => {
      clearTimeout(timer);
      resolve(out.trim());
    });
    child.stdin.on("error", () => {});
    child.stdin.end(JSON.stringify(payload));
  });
}

const textOf = (parts) =>
  (parts ?? [])
    .filter((p) => p.type === "text" && !p.synthetic && !p.ignored)
    .map((p) => p.text)
    .join("\n")
    .trim();

/** Normalized entries ({kind, text, time}) as Claude transcript JSONL, the format `openkb hook` digests. */
function toTranscript(title, entries) {
  const lines = title ? [{ type: "ai-title", aiTitle: title }] : [];
  for (const { kind, text, time } of entries) {
    if (!text) continue;
    const timestamp = new Date(time ?? Date.now()).toISOString();
    const message = { content: text };
    if (kind === "summary") lines.push({ type: "user", isCompactSummary: true, timestamp, message });
    else lines.push({ type: kind, timestamp, message });
  }
  return lines.map((l) => JSON.stringify(l)).join("\n");
}

/**
 * Shared behavior. `api` adapts one OpenCode plugin API generation:
 * session(id) -> {parentID, title, directory}, entries(id) -> normalized messages.
 */
function createCore(api, fallbackCwd) {
  const pending = new Map(); // sessionID -> openkb hits for the next model request
  const started = new Set(); // sessions that already got the recall pack
  const sessions = new Map(); // sessionID -> Promise<session info>
  const info = (id) => {
    if (!sessions.has(id)) sessions.set(id, api.session(id).catch(() => ({})));
    return sessions.get(id);
  };
  const payload = async (id, event, extra = {}) => ({
    hook_event_name: event,
    session_id: id.replace(/^ses_/, ""),
    cwd: (await info(id)).directory || fallbackCwd,
    ...extra,
  });
  // Subagent sessions get recall through the subagent prompt and roll into the parent snapshot.
  const isChild = async (id) => Boolean((await info(id)).parentID);

  return {
    async prompt(id, text) {
      if (!id || (await isChild(id))) return;
      const hits = text ? await runHook(await payload(id, "UserPromptSubmit", { prompt: text })) : "";
      if (hits) pending.set(id, hits);
      else pending.delete(id);
    },
    /** System texts to add to the next model request of this session. */
    async context(id) {
      if (!id || (await isChild(id))) return [];
      const out = [];
      if (!started.has(id)) {
        started.add(id);
        const pack = await runHook(await payload(id, "SessionStart"));
        if (pack) out.push(pack);
      }
      if (pending.has(id)) out.push(pending.get(id));
      return out;
    },
    /** Subagent prompt with openkb hits appended, or null when unchanged. */
    async subagentPrompt(id, prompt) {
      if (typeof prompt !== "string" || !id) return null;
      const hits = await runHook(await payload(id, "UserPromptSubmit", { prompt }));
      return hits ? `${prompt}\n\n${hits}` : null;
    },
    async snapshot(id, event) {
      try {
        if (!id || (await isChild(id))) return;
        sessions.delete(id); // refresh the title
        const [session, entries] = await Promise.all([info(id), api.entries(id)]);
        const dir = mkdtempSync(join(tmpdir(), "openkb-"));
        try {
          const path = join(dir, "transcript.jsonl");
          writeFileSync(path, toTranscript(session.title, entries), { mode: 0o600 });
          await runHook(await payload(id, event, { transcript_path: path }));
        } finally {
          rmSync(dir, { recursive: true, force: true });
        }
      } catch {}
    },
  };
}

const isSubagentTool = (name) => name === "subagent" || name === "task";

/** OpenCode 1.x plugin. */
export const OpenkbPlugin = async ({ client, directory, worktree }) => {
  const core = createCore(
    {
      session: async (id) => {
        const s = (await client.session.get({ path: { id } })).data ?? {};
        return { parentID: s.parentID, title: s.title, directory: s.directory };
      },
      entries: async (id) =>
        ((await client.session.messages({ path: { id } })).data ?? []).map(({ info, parts }) => ({
          kind: info.role === "assistant" && info.summary ? "summary" : info.role,
          text: textOf(parts),
          time: info.time?.created,
        })),
    },
    worktree || directory,
  );
  return {
    "chat.message": async (input, output) => core.prompt(input.sessionID, textOf(output.parts)),
    "experimental.chat.system.transform": async (input, output) => {
      output.system.push(...(await core.context(input.sessionID)));
    },
    "tool.execute.before": async (input, output) => {
      if (!isSubagentTool(input.tool)) return;
      const prompt = await core.subagentPrompt(input.sessionID, output.args?.prompt);
      if (prompt) output.args.prompt = prompt;
    },
    event: async ({ event }) => {
      const id = event.properties?.sessionID;
      if (event.type === "session.idle") await core.snapshot(id, "Stop");
      else if (event.type === "session.compacted") await core.snapshot(id, "PostCompact");
    },
  };
};

/** OpenCode 2.x plugin setup. */
async function setup(ctx) {
  if (typeof ctx?.session?.hook !== "function") return async () => {};
  const assistantText = (content) =>
    (content ?? [])
      .filter((c) => c.type === "text")
      .map((c) => c.text)
      .join("\n")
      .trim();
  const core = createCore(
    {
      session: async (sessionID) => {
        const s = (await ctx.session.get({ sessionID })) ?? {};
        return { parentID: s.parentID, title: s.title, directory: s.location?.directory };
      },
      entries: async (sessionID) =>
        ((await ctx.session.context({ sessionID })) ?? []).map((m) => ({
          kind: m.type === "compaction" ? "summary" : m.type,
          text:
            m.type === "user"
              ? m.text
              : m.type === "assistant"
                ? assistantText(m.content)
                : m.type === "compaction" && m.status === "completed"
                  ? m.summary
                  : "",
          time: m.time?.created,
        })),
    },
    process.cwd(),
  );
  const guard = (fn) => async (event) => {
    try {
      await fn(event);
    } catch {}
  };
  const registrations = [
    await ctx.session.hook("prompt", guard((e) => core.prompt(e.sessionID, e.prompt?.text))),
    await ctx.session.hook(
      "context",
      guard(async (e) => {
        for (const text of await core.context(e.sessionID)) e.system.push({ type: "text", text });
      }),
    ),
    await ctx.session.hook("experimental.idle", guard((e) => core.snapshot(e.sessionID, "Stop"))),
  ];
  if (typeof ctx.tool?.hook === "function") {
    registrations.push(
      await ctx.tool.hook(
        "execute.before",
        guard(async (e) => {
          if (!isSubagentTool(e.tool)) return;
          const prompt = await core.subagentPrompt(e.sessionID, e.input?.prompt);
          if (prompt) e.input = { ...e.input, prompt };
        }),
      ),
    );
  }
  return async () => {
    for (const r of registrations) await r?.dispose?.();
  };
}

export default { id: "openkb", server: OpenkbPlugin, setup };
