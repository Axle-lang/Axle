#!/usr/bin/env node
// Measures an axle-lsp: how long an edit takes to show, and the memory kept.
//
//   node tools/scripts/measure-lsp.mjs <axle-lsp> [reached|loose|unreached|broken]
//
// It writes a project of its own in a temporary folder and talks to the server the
// way an editor does. The shapes differ in how many programs the server needs:
//
//   reached     every open file is imported by the entry, so one program serves all
//   loose       the entry imports nothing
//   unreached   each open file is a unit of its own over the whole project
//   broken      every other edit leaves the file with a syntax error
//
// Two servers are compared by running it on each of them, on the same machine.

import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const MODULES = 60;
const METHODS = 25;
const OPEN_FILES = 8;
const EDITS = 20;
/** How long neither side says anything before it is taken to be idle. */
const QUIET_MS = 1500;
const SHAPES = ["reached", "loose", "unreached", "broken"];

const [server, shape = "reached"] = process.argv.slice(2);
if (!server || !SHAPES.includes(shape)) {
    console.error(`usage: node tools/scripts/measure-lsp.mjs <axle-lsp> [${SHAPES.join("|")}]`);
    process.exit(2);
}

const numbers = (count) => Array.from({ length: count }, (_, at) => at);
const lines = (count, line) => numbers(count).map(line).join("");

function moduleText(at) {
    const methods = lines(
        METHODS,
        (step) => `    /// Step ${step}.
    pub fn step${step}(self, a : i32, b : i32) : i32 {
        var v = a * ${step} + self.n;
        for (let i of 0..b) { v = v + i * a - (v % 7); }
        return v;
    }
`,
    );
    return `/// Module ${at}.
class Node${at} {
    n : i32;
    Node${at}(n : i32) { self.n = n; }
${methods}}
`;
}

const imports = lines(MODULES, (at) => `use crate::m${at}::Node${at};\n`);

function entryText() {
    if (shape === "loose") return "fn main() : i32 { return 0; }\n";
    const calls = lines(MODULES, (at) => `    let x${at} = new Node${at}(${at});\n    t = t + x${at}.step0(1, 2);\n`);
    return `${imports}fn main() : i32 {\n    var t = 0;\n${calls}    return t;\n}\n`;
}

function writeProject(root) {
    mkdirSync(join(root, "src"));
    writeFileSync(join(root, "axle.toml"), '[package]\nname = "probe"\nversion = "0.1.0"\n');
    writeFileSync(join(root, "src", "main.axle"), entryText());
    numbers(MODULES).forEach((at) => writeFileSync(join(root, "src", `m${at}.axle`), moduleText(at)));
    numbers(OPEN_FILES).forEach((at) => {
        const body = `fn probe${at}() : i32 {\n    let a = new Node${at}(1);\n    return a.step1(2, 3);\n}\n`;
        writeFileSync(join(root, "src", `u${at}.axle`), imports + body);
    });
}

/** The client half of the protocol, over the pipes of one server. */
class Client {
    constructor(child) {
        this.child = child;
        this.received = Buffer.alloc(0);
        this.lastMessage = Date.now();
        this.nextId = 1;
        this.answers = new Map();
        this.onDiagnostics = () => {};
        child.stdout.on("data", (chunk) => this.receive(chunk));
    }

    send(message) {
        const body = Buffer.from(JSON.stringify({ jsonrpc: "2.0", ...message }));
        this.child.stdin.write(`Content-Length: ${body.length}\r\n\r\n`);
        this.child.stdin.write(body);
        this.lastMessage = Date.now();
    }

    notify(method, params) {
        this.send({ method, params });
    }

    /** The answer to a request, with the milliseconds it took. */
    request(method, params) {
        const id = this.nextId++;
        const asked = performance.now();
        return new Promise((resolve) => {
            this.answers.set(id, (message) => resolve({ result: message.result, took: performance.now() - asked }));
            this.send({ id, method, params });
        });
    }

    receive(chunk) {
        this.received = Buffer.concat([this.received, chunk]);
        for (;;) {
            const head = this.received.indexOf("\r\n\r\n");
            if (head < 0) return;
            const length = Number(/Content-Length: (\d+)/.exec(this.received.toString("latin1", 0, head))[1]);
            const end = head + 4 + length;
            if (this.received.length < end) return;
            const message = JSON.parse(this.received.toString("utf8", head + 4, end));
            this.received = this.received.subarray(end);
            this.lastMessage = Date.now();
            this.dispatch(message);
        }
    }

    dispatch(message) {
        if (message.method === "textDocument/publishDiagnostics") this.onDiagnostics(message.params);
        else if (message.method && message.id !== undefined) this.send({ id: message.id, result: null });
        else if (this.answers.has(message.id)) {
            this.answers.get(message.id)(message);
            this.answers.delete(message.id);
        }
    }

    /** The milliseconds until the diagnostics of `version` of a file are shown. */
    shown(uri, version) {
        const asked = performance.now();
        return new Promise((resolve) => {
            this.onDiagnostics = (params) => {
                if (params.uri === uri && params.version === version) resolve(performance.now() - asked);
            };
        });
    }

    async idle() {
        while (Date.now() - this.lastMessage < QUIET_MS) {
            await new Promise((resolve) => setTimeout(resolve, 100));
        }
    }
}

/** The memory the process holds for itself, in MB. */
function memoryOf(pid) {
    const run = (program, args) => Number(execFileSync(program, args).toString().trim());
    switch (process.platform) {
        case "win32":
            return run("powershell", ["-NoProfile", "-Command", `(Get-Process -Id ${pid}).PrivateMemorySize64`]) / 2 ** 20;
        case "linux":
            return Number(/RssAnon:\s+(\d+)/.exec(readFileSync(`/proc/${pid}/status`, "utf8"))[1]) / 2 ** 10;
        default:
            return run("ps", ["-o", "rss=", "-p", String(pid)]) / 2 ** 10;
    }
}

const median = (values) => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)];
const report = (what, value, unit) => console.log(`${what.padEnd(36)} ${Math.round(value)} ${unit}`);

async function measure(client, root) {
    const uri = (file) => pathToFileURL(join(root, "src", file)).href;
    const textOf = (file) => readFileSync(join(root, "src", file), "utf8");
    const open = (file) =>
        client.notify("textDocument/didOpen", {
            textDocument: { uri: uri(file), languageId: "axle", version: 1, text: textOf(file) },
        });
    const memory = (when) => report(`memory, ${when}`, memoryOf(client.child.pid), "MB");

    await client.request("initialize", { processId: null, rootUri: pathToFileURL(root).href, capabilities: {} });
    client.notify("initialized", {});
    open("main.axle");
    await client.idle();
    memory("one file open");

    const files = numbers(OPEN_FILES).map((at) => `${shape === "unreached" ? "u" : "m"}${at}.axle`);
    files.forEach(open);
    await client.idle();
    memory(`${OPEN_FILES + 1} files open`);

    const edited = files[0];
    const textDocument = { uri: uri(edited) };
    const delays = [];
    for (const edit of numbers(EDITS)) {
        const version = edit + 2;
        const isBroken = shape === "broken" && edit % 2 === 1;
        const text = textOf(edited) + (isBroken ? "fn bad( {\n" : `// ${edit}\n`);
        const shown = client.shown(textDocument.uri, version);
        client.notify("textDocument/didChange", {
            textDocument: { ...textDocument, version },
            contentChanges: [{ text }],
        });
        delays.push(await shown);
    }
    report("edit to diagnostics, median", median(delays), "ms");
    await client.idle();
    memory(`after ${EDITS} edits`);

    const colours = await client.request("textDocument/semanticTokens/full", { textDocument });
    report("colours of the file", colours.took, "ms");
    const lenses = await client.request("textDocument/codeLens", { textDocument });
    report(`lenses of the file (${lenses.result?.length ?? 0})`, lenses.took, "ms");
    const started = performance.now();
    await Promise.all((lenses.result ?? []).map((lens) => client.request("codeLens/resolve", lens)));
    report("counts of its lenses", performance.now() - started, "ms");
}

const root = mkdtempSync(join(tmpdir(), "axle-lsp-"));
writeProject(root);
const child = spawn(server, [], { stdio: ["pipe", "pipe", "ignore"] });
child.on("error", (error) => {
    console.error(`measure-lsp: ${error.message}`);
    process.exit(1);
});
try {
    await measure(new Client(child), root);
} finally {
    child.once("exit", () => rmSync(root, { recursive: true, force: true }));
    child.kill();
}
