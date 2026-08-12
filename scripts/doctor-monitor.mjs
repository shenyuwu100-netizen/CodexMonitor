import { spawnSync } from "node:child_process";

const commands = process.platform === "win32"
  ? [["where.exe", ["node"]], ["where.exe", ["codex"]]]
  : [["sh", ["-c", "command -v node"]], ["sh", ["-c", "command -v codex"]]];

const missing = [];
for (const [command, args] of commands) {
  const result = spawnSync(command, args, { stdio: "ignore", shell: false });
  if (result.status !== 0) missing.push(args.at(-1));
}

if (missing.length > 0) {
  console.error(`Monitor doctor: missing ${missing.join(", ")}`);
  process.exit(1);
}

console.log("Monitor doctor: Node and Codex CLI detected; no CMake/LLVM/Whisper dependency.");
