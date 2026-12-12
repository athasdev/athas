import { createHash } from "node:crypto";
import { cpSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { gzipSync } from "node:zlib";

const source = "target/web/release";
const site = "target/web/site";
const wasm = readFileSync(`${source}/athas_web_bg.wasm`);
await WebAssembly.compile(wasm);
const js = readFileSync(`${source}/athas_web.js`);
const hash = createHash("sha256").update(js).update(wasm).digest("hex").slice(0, 16);
const assets = `${site}/app/${hash}`;
mkdirSync(assets, { recursive: true });
cpSync(source, assets, { recursive: true, filter: path => !/\.(wasm|html)$/.test(path) });

// Keep each static asset below the Worker file limit even as the editor grows.
const compressed = gzipSync(wasm, { level: 9 });
const size = 20 * 1024 * 1024;
const parts = [];
for (let offset = 0; offset < compressed.length; offset += size) {
  const name = `/app/${hash}/${parts.length}.bin`;
  writeFileSync(site + name, compressed.subarray(offset, offset + size));
  parts.push(name);
}
const html = readFileSync(`${source}/index.html`, "utf8");
const loader = `<script type="module">
    try {
        const [bindings, ...chunks] = await Promise.all([
            import("/app/${hash}/athas_web.js"),
            ...${JSON.stringify(parts)}.map(async path => {
                const response = await fetch(path);
                if (!response.ok) throw new Error("Failed to download Athas");
                return response.blob();
            }),
        ]);
        const stream = new Blob(chunks).stream().pipeThrough(new DecompressionStream("gzip"));
        await bindings.default({ module_or_path: new Response(stream, {
            headers: { "Content-Type": "application/wasm" }
        }) });
        document.querySelector("main").remove();
    } catch (error) {
        console.error(error);
        document.querySelector("main").innerHTML = 'Could not start Athas. <a href="/app/">Retry</a> or <a href="/dashboard/overview">open account overview</a>.';
    }
</script>`;
const page = html.replace(/<script type="module">[\s\S]*?<\/script>/,
  '<main style="color:GrayText;font:14px system-ui;padding:24px">Opening Athas…</main>' + loader);
if (page === html) throw new Error("Missing workbench entry point");
writeFileSync(`${site}/app/index.html`, page);
writeFileSync(`${site}/_headers`, `/app/*
  X-Content-Type-Options: nosniff
  X-Robots-Tag: noindex
  Referrer-Policy: no-referrer
/app/${hash}/*
  Cache-Control: public, max-age=31536000, immutable
`);
