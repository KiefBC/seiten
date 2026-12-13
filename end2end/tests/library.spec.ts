import { test, expect } from "@playwright/test";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, rmSync, rmdirSync } from "node:fs";
import { createServer } from "node:http";
import { type AddressInfo, createServer as createSocket } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

test("sync, classify, reload and export only the canon episodes", async ({ page }) => {
  const dir = mkdtempSync(join(tmpdir(), "seiten-test-"));
  const db = join(dir, "test.sqlite");
  const token = "test-token-must-stay-on-server";
  const writes: URL[] = [];
  let fail = false;
  const plex = createServer((req, res) => {
    const url = new URL(req.url!, "http://localhost");
    if (req.headers["x-plex-token"] !== token || url.searchParams.has("X-Plex-Token")) {
      res.writeHead(401).end();
      return;
    }
    function send(data: object) {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ MediaContainer: data }));
    }
    switch (url.pathname) {
      case "/":
        return send({ machineIdentifier: "machine1", Directory: [{ key: "library", title: "Library" }] });
      case "/library/sections":
        return send({ Directory: [
          { key: "1", type: "movie", title: "Movies" },
          { key: "2", type: "show", title: "Animation" },
        ] });
      case "/library/sections/2/all": {
        if (fail) return res.writeHead(503).end();
        const offset = Number(req.headers["x-plex-container-start"]);
        return send({ size: 1, totalSize: 2, offset, Metadata: [
          offset === 0 ? { ratingKey: "11", title: "Naruto", year: 2002, thumb: "/library/metadata/11/thumb/700" }
            : { ratingKey: "12", title: "Unlisted Show", Country: [{tag:"Japan"}], thumb: "/playlists" },
        ] });
      }
      case "/library/metadata/11/thumb/700":
        res.writeHead(200, {"content-type": "image/png"});
        res.end(Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=", "base64"));
        return;
      case "/library/metadata/11/allLeaves":
      case "/library/metadata/12/allLeaves":
        return send({ Metadata: [5, 2, 3, 4, 1, 0].map((index) => ({
          ratingKey: String(100 + index), index: index || 1, parentIndex: index ? 1 : 0,
          title: index ? "Episode " + index : "Special",
        })) });
      case "/playlists": {
        const list = { ratingKey: "50", title: "Naruto · Canon (Seiten)" };
        if (req.method === "POST") writes.push(url);
        return send({ Metadata: writes.length ? [list] : [] });
      }
      case "/playlists/50/items":
        return send({ Metadata: [{ ratingKey: "101" }, { ratingKey: "105" }] });
      default:
        res.writeHead(404).end();
    }
  });
  plex.listen(0, "127.0.0.1");
  await once(plex, "listening");
  // Isolate the app from the checkout's .env and disable external downloads.
  const socket = createSocket();
  socket.listen(0, "127.0.0.1");
  await once(socket, "listening");
  const address = "127.0.0.1:" + (socket.address() as AddressInfo).port;
  socket.close();
  await once(socket, "close");
  const app = spawn(resolve("../target/debug/server"), [], {
    cwd: dir, stdio: ["ignore", "ignore", "inherit"],
    env: {
      PATH: process.env.PATH, HOME: dir, LEPTOS_SITE_ADDR: address,
      LEPTOS_SITE_ROOT: resolve("../target/site"), LEPTOS_OUTPUT_NAME: "seiten",
      HTTPS_PROXY: "http://127.0.0.1:1", NO_PROXY: "127.0.0.1",
      DATABASE_URL: "sqlite://" + db + "?mode=rwc",
      PLEX_URL: "http://127.0.0.1:" + (plex.address() as AddressInfo).port, PLEX_TOKEN: token,
    },
  });
  const errors: string[] = [];
  page.on("pageerror", e => errors.push(e.message));
  try {
    const host = "http://" + address;
    await expect.poll(async () => {
      if (app.exitCode !== null) throw new Error("Isolated app exited");
      return page.request.get(host).then(r => r.ok()).catch(() => false);
    }).toBe(true);
    execFileSync("sqlite3", [db, `
      INSERT INTO series(id,slug,title,last_fetched) VALUES
        (randomblob(16),'naruto','Naruto',strftime('%Y-%m-%dT%H:%M:%SZ','now'));
      WITH guide(n,kind) AS (VALUES (1,'canon'),(2,'mixed'),(3,'filler'),(4,'unknown'),(5,'anime_canon'))
      INSERT INTO episodes(id,show_id,episode_num,episode_type)
      SELECT randomblob(16),series.id,n,kind FROM guide,series;
    `]);
    await page.goto(host, { waitUntil: "networkidle" });
    const crossOrigin = await page.request.post(host, {headers:{Origin:"https://example.com"}});
    expect(crossOrigin.status()).toBe(403);
    const button = (name: string | RegExp) => page.getByRole("button", { name });
    await button("Sync Plex").click();
    await expect(page.getByRole("status")).toContainText("Synced 2 series");
    await expect(page.locator(".card")).toHaveCount(2);
    expect(await page.content()).not.toContain(token);
    const poster = await page.request.get(host + "/posters/11");
    expect(poster.status()).toBe(200);
    expect(poster.headers()["content-type"]).toBe("image/png");
    expect((await page.request.get(host + "/posters/12")).status()).toBe(404);
    await page.getByRole("searchbox").fill("naruto");
    await expect(page.locator(".card")).toHaveCount(1);
    await page.locator(".card").click();
    await expect(page.locator("li")).toHaveCount(2);
    await expect(page.locator("li").last()).toContainText("Anime canon");
    for (const [name, count] of [["Mixed",1],["Filler",1],["Unknown",2],["All",6]] as const) {
      await button(new RegExp("^" + name)).click();
      await expect(page.locator("li")).toHaveCount(count);
    }
    await button("Create Plex playlist").click();
    await expect(page.getByRole("status")).toContainText("Created");
    expect(writes[0].searchParams.get("uri")).toBe("server://machine1/com.plexapp.plugins.library/library/metadata/101,105");
    expect(writes[0].searchParams.get("type")).toBe("video");
    expect(writes[0].searchParams.get("smart")).toBe("0");
    await button("Create Plex playlist").click();
    await expect(page.getByRole("status")).toContainText("already up to date");
    expect(writes).toHaveLength(1);
    await page.setViewportSize({ width: 375, height: 812 });
    await page.reload({waitUntil:"networkidle"});
    await expect(page.locator("li")).toHaveCount(2);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(375);
    await page.locator("nav").getByText("Library").click();
    fail = true;
    await button("Sync Plex").click();
    await expect(page.getByRole("status")).toContainText("Plex rejected");
    await expect(page.locator(".card")).toHaveCount(2);
    await page.locator(".card").filter({hasText:"Unlisted"}).click();
    await expect(button("Create Plex playlist")).toBeDisabled();
    await page.getByRole("combobox").fill("https://example.com/shows/naruto");
    await button("Link guide").click();
    await expect(page.getByRole("status")).toContainText("Enter an AnimeFillerList");
    await page.getByRole("combobox").fill("naruto");
    await button("Link guide").click();
    await expect(page.locator("li")).toHaveCount(2);
    await expect(button("Create Plex playlist")).toBeEnabled();
    fail = false;
    await page.locator("nav").getByText("Library").click();
    await button("Sync Plex").click();
    await expect(page.getByRole("status")).toContainText("2 matched");
    expect(errors).toEqual([]);
  } finally {
    if (app.exitCode === null) {
      const done = once(app,"exit");
      app.kill();
      await done;
    }
    plex.close();
    for (const suffix of ["","-journal","-shm","-wal"]) rmSync(db+suffix, {force:true});
    rmdirSync(dir);
  }
});
