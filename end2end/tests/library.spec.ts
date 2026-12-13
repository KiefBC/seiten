import { test as base, type Locator, expect } from "@playwright/test";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtempSync, rmSync, rmdirSync } from "node:fs";
import { createServer } from "node:http";
import { type AddressInfo, createServer as createSocket } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

type Site = {
  host: string;
  db: string;
  mockUrl: string;
  button: (name: string | RegExp) => Locator;
  nav: (name: string) => Locator;
  sync: () => Promise<void>;
  mock: ReturnType<typeof mockState>;
};

function mockState() {
  return {
    machine: "machine1", section: 2, fail: false, omitKey: "",
    pageFault: null as "changed total" | "duplicate key" | null,
    holdEpisodes: false,
    releaseEpisodes: undefined as (() => void) | undefined,
    scans: 0, aniListAttempts: 0, missing: -1,
    writes: [] as URL[],
    collections: new Map<string, { title: string; keys: string[] }>(),
    extraEpisodes: [] as number[][],
  };
}

const token = "test-token-must-stay-on-server";
const webhookToken = "mock-tautulli-secret";

const test = base.extend<{site: Site}>({
  site: async ({page}, use) => {
    const mock = mockState();
    const {writes, collections, extraEpisodes} = mock;
    const dir = mkdtempSync(join(tmpdir(), "seiten-test-"));
    const db = join(dir, "test.sqlite");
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
      function paged(items: {ratingKey: string}[]) {
        const offset = Number(req.headers["x-plex-container-start"]);
        const page = items.slice(offset, offset + 100);
        let totalSize = items.length;
        if (url.pathname === "/library/metadata/12/allLeaves") {
          // Both pages are individually valid. Only comparing them reveals the error.
          if (mock.pageFault === "changed total" && offset === 0) totalSize++;
          if (mock.pageFault === "duplicate key" && offset > 0) {
            page[0] = {...page[0], ratingKey: items[0].ratingKey};
          }
        }
        const reply = () => send({librarySectionID: mock.section, size: page.length, totalSize, offset, Metadata: page});
        if (mock.holdEpisodes && url.pathname === "/library/metadata/11/allLeaves") {
          mock.holdEpisodes = false;
          mock.releaseEpisodes = reply;
          return;
        }
        return reply();
      }
      const uriKeys = () => url.searchParams.get("uri")!.split("/").pop()!.split(",");
      const members = url.pathname.match(/^\/library\/collections\/(\d+)\/items$/);
      if (members) {
        const collection = collections.get(members[1]);
        if (!collection) return res.writeHead(404).end();
        if (req.method === "PUT") {
          writes.push(url);
          collection.keys.push(...uriKeys().filter(key => key !== mock.omitKey));
          return res.writeHead(200).end();
        }
        // Plex can sort the collection differently and cap the page size.
        return paged([...collection.keys].reverse().map(ratingKey => ({ratingKey})));
      }
      switch (url.pathname) {
        case "/":
          return send({ machineIdentifier: mock.machine, Directory: [{ key: "library", title: "Library" }] });
        case "/library/sections":
          mock.scans++;
          return send({ Directory: [
            { key: "1", type: "movie", title: "Movies" },
            { key: "2", type: "show", title: "Animation" },
          ] });
        case "/library/sections/2/all": {
          if (mock.fail) return res.writeHead(503).end();
          const offset = Number(req.headers["x-plex-container-start"]);
          return send({ size: 1, totalSize: 2, offset, Metadata: [
            offset === 0 ? { ratingKey: "11", title: "Naruto", year: 2002, Genre: [{tag:"Action"},{tag:"Slice of Life"},{tag:"Adventure"}], thumb: "/library/metadata/11/thumb/700" }
              : { ratingKey: "12", title: "Unlisted Show", Genre: [{tag:"Slice of Life"},{tag:"Action"}], Country: [{tag:"Japan"}], thumb: "/library/collections" },
          ] });
        }
        case "/library/metadata/11/thumb/700":
          res.writeHead(200, {"content-type": "image/png"});
          res.end(Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=", "base64"));
          return;
        case "/library/metadata/11/allLeaves":
        case "/library/metadata/12/allLeaves":
          return paged([
            [5, 2, 1], [2, 1, 2], [3, 1, 3], [4, 1, 4], [1, 1, 1], [0, 0, 1],
            ...extraEpisodes,
          ].filter(([absolute]) => absolute !== mock.missing).map(([absolute, parentIndex, index]) => ({
            ratingKey: String(100 + absolute), parentIndex, index,
            title: absolute ? "Episode " + absolute : "Special",
            ...(absolute === 1 && {Media: [{
              videoResolution: "1080", width: 1920, height: 1080, videoCodec:"h264",
              audioCodec:"aac", audioChannels:2, bitrate:4210, container:"mkv",
              Part:[{file:"/private/path/episode.mkv", size:536870912, Stream:[
                {streamType:2, language:"Japanese", codec:"aac", channels:2},
                {streamType:3, language:"English", codec:"srt"},
              ]}],
            }]}),
          })));
        case "/library/sections/2/collections":
          return send({ librarySectionID: "2", size: collections.size,
            Metadata: Array.from(collections, ([ratingKey, {title}]) =>
              ({ ratingKey, title, type: "collection", subtype: "episode", smart: false })) });
        case "/library/collections": {
          if (req.method !== "POST") return res.writeHead(405).end();
          writes.push(url);
          const title = url.searchParams.get("title")!;
          const ratingKey = String(50 + collections.size);
          collections.set(ratingKey, {title, keys: uriKeys()});
          return send({ Metadata: [{ratingKey, title, type: "collection", subtype: "episode"}] });
        }
        default:
          res.writeHead(404).end();
      }
    });
    // Refuse all outbound HTTPS and count AniList attempts without contacting it.
    plex.on("connect", (request, socket) => {
      if (request.url === "graphql.anilist.co:443") mock.aniListAttempts++;
      socket.destroy();
    });
    plex.listen(0, "127.0.0.1");
    await once(plex, "listening");
    const mockUrl = "http://127.0.0.1:" + (plex.address() as AddressInfo).port;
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
        HTTPS_PROXY: mockUrl, NO_PROXY: "127.0.0.1",
        DATABASE_URL: "sqlite://" + db + "?mode=rwc",
        RECOMMENDATION_TTL_SECONDS: "1200", TAUTULLI_WEBHOOK_TOKEN: webhookToken,
        PLEX_URL: mockUrl, PLEX_TOKEN: token,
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
        INSERT INTO episodes(id,show_id,episode_num,episode_type,title)
        SELECT randomblob(16),series.id,n,kind,'Episode ' || n FROM guide,series;
      `]);
      const button = (name: string | RegExp) => page.getByRole("button", { name });
      const nav = (name:string) => page.getByRole("navigation").getByText(name, {exact:true});
      // Stub optional discovery responses. Plex still talks to the test server.
      const picks = Array.from({length:10}, (_,i) => ({
        id:i+1, title:"Show " + i, image:null, score:84, reason:"Community pick", library_id:null, airing:null,
      }));
      await page.route("**/api/get_discovery*", route=>route.fulfill({json:{
        upcoming:picks.map(pick=>({...pick,library_id:pick.id===1?"11":null,airing:[2, Math.floor(Date.now()/1000)+900]})), recommendations:picks,
      }}));
      await page.route("**/api/get_suggestions*", route=>route.fulfill({json:[picks[5]]}));
      await page.route("**/api/get_show_info*", route=>route.fulfill({json:{
        links:[["AniList","https://anilist.co/anime/20"]], score:80, image:null,
        studio:"Studio Pierrot", genres:["Adventure"], description:"A young ninja.",
      }}));
      await page.emulateMedia({reducedMotion:"reduce"});
      await page.goto(host, { waitUntil: "networkidle" });
      const sync = async () => {
        await button("Sync Plex").click();
        await expect(page.getByRole("status")).toContainText("Synced 2 series");
      };
      await use({host, db, mockUrl, button, nav, sync, mock});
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
  },
});

test.use({ timezoneId: "America/Los_Angeles" });

test("home controls, keyboard navigation and private settings", async ({ page, site }) => {
  const { button, nav, host, mockUrl, sync } = site;
  await expect(page.getByRole("heading",{name:"Upcoming episodes"})).toBeVisible();
  await expect(page.getByRole("region",{name:"Recommended for you"})).toBeVisible();
  await expect(page.locator(".on-air .no-feed")).toContainText("your library");
  await expect(page.locator(".on-air .pick")).toHaveCount(0);
  await expect(button("Play recommendations")).toBeVisible();
  const rail = page.locator(".for-you .rail");
  await button("Next recommendations").click();
  await expect.poll(() => rail.evaluate(el=>el.scrollLeft)).toBeGreaterThan(0);
  await button("Previous recommendations").click();
  await expect.poll(() => rail.evaluate(el=>el.scrollLeft)).toBe(0);
  await button("Play recommendations").click();
  await button("Pause recommendations").click();
  const menu = page.getByRole("dialog", {name:"Site menu"});
  await button("Open menu").press("Enter");
  await expect(button("Close menu")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(button("Open menu")).toBeFocused();
  await button("Open menu").click();
  await menu.getByRole("link", {name:"Settings"}).press("Enter");
  await expect(page).toHaveURL(host + "/settings");
  await expect(menu).toBeHidden();
  await expect(page.getByRole("heading", {name:"Settings"})).toBeVisible();
  await expect(page.getByText("20 minutes")).toHaveCount(2);
  await expect(page.getByText("Planned", {exact:true})).toHaveCount(2);
  await page.reload({waitUntil:"networkidle"});
  await expect(page.locator("summary")).toHaveText(["PlexConfigured", "TautulliEnabled"]);
  for (const secret of [token, webhookToken, mockUrl]) {
    expect(await page.content()).not.toContain(secret);
  }
  await page.setViewportSize({width:320,height:720});
  await page.locator("summary").last().press("Enter");
  await expect(page.getByText("/webhooks/tautulli/recently-added", {exact:true})).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(320);
  await page.emulateMedia({reducedMotion:"no-preference"});
  await button("Open menu").click();
  await expect(menu.getByRole("link", {name:"Settings"})).toHaveAttribute("aria-current","page");
  await button("Close menu").click();
  await expect(menu).toBeHidden();
  await nav("Home").click();
  await page.setViewportSize({width:375,height:812});
  await expect(page.locator(".for-you .pick").first()).toContainText("84%");
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(375);
  await nav("Calendar").click();
  await expect(page.locator(".calendar-sync")).toContainText("Sync your Plex library");
  await nav("Home").click();
  await page.setViewportSize({width:1280,height:850});
  const crossOrigin = await page.request.post(host, {headers:{Origin:"https://example.com"}});
  expect(crossOrigin.status()).toBe(403);
  await sync();
  await expect(page.getByRole("status")).toHaveCount(0,{timeout:6500});
  await expect(page.locator(".on-air .pick")).toHaveCount(1);
  await expect(page.locator(".on-air .pick")).toHaveAttribute("href","/?series=11");
});

test("calendar groups local broadcasts and handles provider outages", async ({ page, site }) => {
  const { button, nav, sync } = site;
  await sync();
  // A late Monday airing is Tuesday in UTC. Build the fixture in the
  // browser's timezone so the week also works across daylight saving changes.
  const dates = await page.evaluate(() => {
    const now = new Date();
    const monday = now.getDate() - (now.getDay() + 6) % 7;
    const local = (day:number, hour:number) => new Date(now.getFullYear(), now.getMonth(), monday + day, hour);
    const isoDay = (day:number) => local(day, 10).toISOString().slice(0, 10);
    return {
      first: local(0, 20).toISOString(), second: local(0, 21).toISOString(),
      prior: local(-1, 23).toISOString(), sunday: local(6, 10).toISOString(),
      monday: isoDay(0), next: isoDay(7), premiere: isoDay(10),
    };
  });
  const event = { id: 1, library_id: "11", season: 2, premiere: false, finale: false };
  const timed = (number:number, at:string) => ({...event, when: {Episode: {number, at}}});
  await page.route("**/api/get_calendar*", route => {
    const body = route.request().postData() ?? "";
    const starts = [
      {...event, id: 2, library_id: "12", premiere:true, when: {Premiere: dates.premiere}},
    ];
    const week = [
      {...timed(4, dates.second), finale: true}, timed(3, dates.first), timed(2, dates.prior),
      {...timed(1, dates.sunday), id: 3, season: 3, premiere:true},
      {...timed(5, dates.first), library_id: "99"},
    ];
    return route.fulfill({json: body.includes("Premieres") ? starts : body.includes(dates.monday) ? week : []});
  });
  await nav("Calendar").click();
  await expect(page.locator("nav a.active")).toHaveText("Calendar");
  const days = page.locator(".dates .day");
  const monday = page.locator(`.day[data-date="${dates.monday}"]`);
  await expect(page.locator(".weekdays span")).toHaveCount(7);
  await expect(page.locator(".day time[aria-current=date]")).toHaveCount(1);
  expect([28,35,42]).toContain(await days.count());
  await expect(page.locator(".calendar img")).toHaveCount(0);
  await expect(monday.locator(".broadcast")).toHaveText(["Naruto S02E03", "Naruto S02E04"]);
  await expect(monday.locator(".broadcast").first()).toHaveAttribute("title", /8:00 PM/);
  await expect(monday.locator(".finale.broadcast")).toHaveText("Naruto S02E04");
  await expect(page.locator(".dates .broadcast.premiere").filter({hasText:"Naruto"})).toHaveText("Naruto S03E01");
  const colors = await page.locator(".dates .broadcast").evaluateAll(links =>
    new Set(links.map(link=>getComputedStyle(link).backgroundColor)).size);
  expect(colors).toBe(3);
  await expect(page.locator(".season-list time")).toHaveAttribute("datetime", dates.premiere);
  const month = await page.locator(".calendar h1").innerText();
  await button("Next month").press("Enter");
  await expect(page.locator(".calendar h1")).not.toHaveText(month);
  await button("Previous month").click();
  await expect(page.locator(".calendar h1")).toHaveText(month);
  await button("Today").click();
  await button(/^Week$/).click();
  await expect(days).toHaveCount(7);
  await expect(page.locator(".dates .broadcast")).toHaveCount(3);
  await button("Previous week").click();
  await expect(page.locator(".calendar-message")).toContainText("No airings scheduled");
  await button("Today").click();
  await button("Next week").press("Enter");
  await expect(days.first()).toHaveAttribute("data-date", dates.next);
  await expect(days.nth(3).locator(".broadcast")).toHaveText("Unlisted Show S02E01");
  await expect(days.nth(3).locator(".broadcast")).toHaveAttribute("title", /Time TBA/);
  await button("Today").click();
  await page.setViewportSize({width:375,height:812});
  await page.reload({waitUntil:"networkidle"});
  // Monday may be in the preceding month, so use a visible day in this month.
  const target = await monday.locator("button").isEnabled() ? monday : days.nth(6);
  await target.locator("button").click();
  await expect(page.locator(".day-agenda .broadcast").first()).toContainText("Naruto");
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(375);
  await expect(page.locator(".status")).toBeInViewport();
  await page.locator(".day-agenda .broadcast").first().click();
  await expect(page.locator(".detail h1")).toHaveText("Naruto");
  await page.unroute("**/api/get_calendar*");
  await nav("Calendar").click();
  await expect(page.locator(".calendar-message")).toContainText("temporarily unavailable");
  await expect(page.locator(".premieres")).toContainText("temporarily unavailable");
});

test("library tags, episode ordering, filters and file details", async ({ page, site }) => {
  const { button, nav, host, sync } = site;
  await sync();
  await nav("Library").click();
  await expect(page.locator(".card")).toHaveCount(2);
  expect(await page.content()).not.toContain(token);
  const poster = await page.request.get(host + "/posters/11");
  expect(poster.status()).toBe(200);
  expect(poster.headers()["content-type"]).toBe("image/png");
  expect((await page.request.get(host + "/posters/12")).status()).toBe(404);
  await page.getByLabel("Browse tags").selectOption("Slice of Life");
  await expect(page.locator(".tag-results .card")).toHaveCount(2);
  await nav("Library").click();
  await page.getByRole("searchbox").fill("naruto");
  await expect(page.locator(".card")).toHaveCount(1);
  await page.locator(".card").click();
  await expect(page.locator("li")).toHaveCount(2);
  const episodeTitles = page.locator(".episode-row strong");
  const episodeNumbers = page.locator(".episode-row .number");
  await expect(episodeTitles).toHaveText(["Episode 5", "Episode 1"]);
  await expect(episodeNumbers).toHaveText(["S02 E01 (5)", "S01 E01 (1)"]);
  await expect(page.locator("li").first()).toContainText("Anime canon");
  await expect(page.locator(".score")).toContainText("80% on AniList");
  await expect(page.getByRole("link",{name:"AniList",exact:true})).toHaveAttribute("href","https://anilist.co/anime/20");
  await page.getByRole("link",{name:"Slice of Life",exact:true}).click();
  await expect(page.getByRole("heading",{name:"Slice of Life"})).toBeVisible();
  await expect(page.locator(".tag-results .card")).toHaveCount(1);
  await expect(page.locator(".tag-results .card")).toContainText("Unlisted Show");
  await expect(page.locator(".tagged-picks .pick")).toContainText("Show 5");
  await page.setViewportSize({width:375,height:812});
  await page.reload({waitUntil:"networkidle"});
  await expect(page.locator(".tag-results .card")).toHaveCount(1);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(375);
  await page.locator(".tag-context").getByText("Naruto",{exact:true}).click();
  await page.setViewportSize({width:1280,height:850});
  const episode = page.locator("button.episode-row").filter({hasText: "Episode 1"});
  await episode.click();
  await expect(episode).toHaveAttribute("aria-expanded","true");
  for(const text of ["episode.mkv","1920 × 1080","Japanese · AAC · 2 ch","English · SRT","512 MiB"]) {
    await expect(page.locator(".media-files")).toContainText(text);
  }
  expect(await page.content()).not.toContain("/private/path");
  await episode.click();
  await expect(page.locator(".media-files")).toHaveCount(0);
  await page.locator("button.episode-row").filter({hasText: "Episode 5"}).click();
  await expect(page.locator(".media-files")).toContainText("No file details");
  for (const [name, count] of [["Mixed",1],["Filler",1],["Unknown",2],["All",6]] as const) {
    await button(new RegExp("^" + name)).click();
    await expect(page.locator("li")).toHaveCount(count);
  }
  await expect(episodeTitles).toHaveText([
    "Episode 5", "Episode 4", "Episode 3", "Episode 2", "Episode 1", "Special",
  ]);
  await expect(episodeNumbers).toHaveText([
    "S02 E01 (5)", "S01 E04 (4)", "S01 E03 (3)", "S01 E02 (2)", "S01 E01 (1)", "S00 E01",
  ]);
});

test("collection export rejects a changed server, section or missing episode", async ({ page, site }) => {
  const { button, nav, mock, sync } = site;
  await sync();
  await nav("Library").click();
  await page.locator(".card").filter({hasText:"Naruto"}).click();
  const {writes} = mock;
  const createCollection = button("Create Plex collection");
  mock.machine = "machine2";
  await createCollection.click();
  await expect(page.getByRole("status")).toContainText("server has changed");
  expect(writes).toHaveLength(0);
  mock.machine = "machine1";
  mock.section = 3;
  await createCollection.click();
  await expect(page.getByRole("status")).toContainText("library has changed");
  expect(writes).toHaveLength(0);
  mock.section = 2;
  mock.missing = 5;
  await createCollection.click();
  await expect(page.getByRole("status")).toContainText("episode list has changed");
  expect(writes).toHaveLength(0);
});

test("filtered exports, guide reuse, paginated writes and incomplete membership", async ({ page, site }) => {
  const { button, nav, mock, sync, db } = site;
  await sync();
  await nav("Library").click();
  await page.locator(".card").filter({hasText:"Naruto"}).click();
  const {writes, collections, extraEpisodes} = mock;
  const episodeNumbers = page.locator(".episode-row .number");
  const createCollection = button("Create Plex collection");
  await button(/^Filler/).click();
  await expect(episodeNumbers).toHaveText(["S01 E03 (3)"]);
  await createCollection.click();
  await expect(page.getByRole("status")).toContainText("Created Plex collection “Naruto · Canon (Seiten)” with 2 episodes");
  expect(writes[0].pathname).toBe("/library/collections");
  expect(writes[0].searchParams.get("sectionId")).toBe("2");
  expect(writes[0].searchParams.get("uri")).toBe("server://machine1/com.plexapp.plugins.library/library/metadata/101,105");
  expect(writes[0].searchParams.get("type")).toBe("4");
  expect(writes[0].searchParams.get("smart")).toBe("0");
  await createCollection.click();
  await expect(page.getByRole("status")).toContainText("already up to date");
  expect(writes).toHaveLength(1);
  await nav("Guides").click();
  const guide = page.locator(".grid:not(.featured) .card").first();
  await expect(guide.locator("img")).toHaveAttribute("src","/posters/11");
  await guide.click();
  await expect(episodeNumbers).toHaveText(["EP 01", "EP 05"]);
  await createCollection.click();
  await expect(page.getByRole("status")).toContainText("already up to date");
  expect(writes).toHaveLength(1);
  await page.setViewportSize({ width: 375, height: 812 });
  await page.reload({waitUntil:"networkidle"});
  await expect(page.getByRole("status")).toHaveCount(0);
  await expect(page.locator("li")).toHaveCount(2);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(375);
  await page.locator("nav").getByText("Library").click();
  // More than one write and read page. Keep the previous collection intact.
  for (let n = 6; n <= 205; n++) extraEpisodes.push([n, 2, n - 4]);
  execFileSync("sqlite3", [db, `
    WITH guide(n) AS (VALUES ${extraEpisodes.map(([n]) => `(${n})`).join(",")})
    INSERT INTO episodes(id,show_id,episode_num,episode_type,title)
    SELECT randomblob(16),series.id,n,'canon','Episode ' || n FROM guide,series;
  `]);
  await button("Sync Plex").click();
  await expect(page.getByRole("status")).toContainText("1 matched");
  await page.locator(".card").filter({hasText: "Naruto"}).click();
  await createCollection.click();
  await expect(page.getByRole("status")).toContainText("Created Plex collection “Naruto · Canon (Seiten) 2” with 202 episodes");
  expect(collections.get("50")!.keys).toEqual(["101", "105"]);
  expect(collections.get("51")!.keys).toEqual(["101", "105", ...extraEpisodes.map(([n]) => String(100 + n))]);
  expect(writes.slice(1).map(url => url.pathname)).toEqual([
    "/library/collections", "/library/collections/51/items", "/library/collections/51/items",
  ]);
  await createCollection.click();
  await expect(page.getByRole("status")).toContainText("already up to date");
  expect(writes).toHaveLength(4);
  // A successful HTTP response alone cannot confirm all episodes were added.
  const edited = collections.get("51")!.keys;
  edited[0] = "103"; // Same count, different key on the final reversed read page.
  const saved = [...edited];
  mock.omitKey = "305"; // Acknowledge the last PUT but lose its final episode.
  await createCollection.click();
  await expect(page.getByRole("status")).toContainText("incomplete collection");
  expect(collections.get("51")!.keys).toEqual(saved);
  expect(collections.get("52")!.keys).toEqual(["101", "105", ...extraEpisodes.slice(0, -1).map(([n]) => String(100 + n))]);
});

test("failed sync preserves saved library and manual guide links survive resync", async ({ page, site }) => {
  const { button, nav, mock, sync } = site;
  await sync();
  await nav("Library").click();
  const createCollection = button("Create Plex collection");
  mock.fail = true;
  await button("Sync Plex").click();
  await expect(page.getByRole("status")).toContainText("Plex rejected");
  await page.reload({waitUntil:"networkidle"});
  await expect(page.locator(".card")).toHaveCount(2);
  await page.locator(".card").filter({hasText:"Unlisted"}).click();
  await expect(createCollection).toBeDisabled();
  await page.getByRole("combobox").fill("https://example.com/shows/naruto");
  await button("Link guide").click();
  await expect(page.getByRole("status")).toContainText("Enter an AnimeFillerList");
  await page.getByRole("combobox").fill("naruto");
  await button("Link guide").click();
  await expect(page.locator("li")).toHaveCount(2);
  await expect(createCollection).toBeEnabled();
  mock.fail = false;
  await page.locator("nav").getByText("Library").click();
  await sync();
  await expect(page.getByRole("status")).toContainText("2 matched");
  await page.reload({waitUntil:"networkidle"});
  await page.locator(".card").filter({hasText:"Unlisted"}).click();
  await expect(page.locator(".episode-row .number")).toHaveText(["S02 E01 (5)", "S01 E01 (1)"]);
});

test("authorized webhook burst syncs once and throttles offline discovery", async ({ page, site }) => {
  const { nav, host, db, mock, sync } = site;
  await sync();
  await nav("Library").click();
  const {writes, extraEpisodes} = mock;
  const webhook = host + "/webhooks/tautulli/recently-added";
  const headers = { Authorization: "Bearer " + webhookToken };
  const before = mock.scans;
  const attemptsBeforeWebhook = mock.aniListAttempts;
  const writesBeforeWebhook = writes.length;
  expect((await page.request.post(webhook)).status()).toBe(401);
  expect((await page.request.post(webhook, {headers:{ ...headers, Origin:"https://example.com" }})).status()).toBe(403);
  extraEpisodes.push([206, 2, 202]);
  for (let i = 0; i < 3; i++) {
    expect((await page.request.post(webhook, { headers })).status()).toBe(202);
  }
  await expect.poll(() => execFileSync("sqlite3", [db,
    "SELECT count(*) FROM plex_shows WHERE episodes LIKE '%Episode 206%'"
  ], {encoding:"utf8"}).trim(), {timeout:10000}).toBe("2");
  await expect.poll(() => mock.aniListAttempts).toBe(attemptsBeforeWebhook + 1);
  // The provider failed. Home must reuse the short retry window.
  await page.unroute("**/api/get_discovery*");
  await nav("Home").click();
  await expect(page.locator(".no-feed")).toHaveCount(2);
  await expect(page.locator(".preview").first().locator(".card")).toHaveCount(2);
  expect(mock.aniListAttempts).toBe(attemptsBeforeWebhook + 1);
  expect(mock.scans).toBe(before + 1);
  expect(writes).toHaveLength(writesBeforeWebhook);
});

for (const fault of ["changed total", "duplicate key"] as const) {
  test(`sync preserves the last snapshot after a ${fault} across Plex pages`, async ({ site, page }) => {
    const { mock, sync, db, button } = site;
    const snapshot = () => execFileSync("sqlite3", [db,
      "SELECT rating_key, slug, episodes, synced_at FROM plex_shows ORDER BY rating_key"
    ], { encoding: "utf8" });
    await sync();
    const saved = snapshot();
    expect(saved).toContain("Episode 5");

    // The first show changes successfully before the second show's last page fails.
    for (let n = 6; n <= 100; n++) mock.extraEpisodes.push([n, 2, n - 4]);
    mock.pageFault = fault;
    await button("Sync Plex").click();
    await expect(page.getByRole("status")).toContainText("incomplete or unexpected data");
    expect(snapshot()).toBe(saved);
    expect(mock.writes).toHaveLength(0);

    mock.pageFault = null;
    await sync();
    expect(snapshot()).toContain("Episode 100");
  });
}

test("a webhook burst during an active scan queues exactly one follow-up", async ({ site, page }) => {
  const { host, mock, db } = site;
  const notify = async () => {
    const response = await page.request.post(host + "/webhooks/tautulli/recently-added", {
      headers: { Authorization: "Bearer " + webhookToken },
    });
    expect(response.status()).toBe(202);
  };

  mock.holdEpisodes = true;
  await notify();
  await expect.poll(() => Boolean(mock.releaseEpisodes), { timeout: 8000 }).toBe(true);
  try {
    // The first response is already captured. Only a fresh scan can see E06 on show 11.
    mock.extraEpisodes.push([6, 2, 2]);
    for (let i = 0; i < 3; i++) await notify();
    expect(mock.scans).toBe(1);
  } finally {
    mock.releaseEpisodes!();
  }
  await expect.poll(() => execFileSync("sqlite3", [db,
    "SELECT count(*) FROM plex_shows WHERE rating_key = '11' AND episodes LIKE '%Episode 6%'"
  ], { encoding: "utf8" }).trim(), { timeout: 10000 }).toBe("1");

  // Observe another full three-second debounce interval to catch a queued third scan.
  await new Promise(resolve => setTimeout(resolve, 3500));
  expect(mock.scans).toBe(2);
  expect(mock.writes).toHaveLength(0);
});
