import { test as base, type Locator, expect } from "@playwright/test";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdirSync, realpathSync, mkdtempSync, rmSync, rmdirSync, statSync, utimesSync, writeFileSync } from "node:fs";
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
    series: {title:"Naruto", year:2002},
    metadata: new Map<number, {title?:string; originallyAvailableAt:string|null}>(),
    showGuid: "", showEdition: "", episodeGuid: "", wrongParent: false, wrongCreateSection: false,
    machine: "machine1", section: 2, html: false, fail: false, omitKey: "",
    pageFault: null as "changed total" | "duplicate key" | null,
    publicSeriesId: 0, disputed: false, supplementalId: 0, holdEpisodes: false, episodeIds: false, auditParts:false, changedEdition:false,
    releaseEpisodes: undefined as (() => void) | undefined,
    scans: 0, aniListAttempts: 0, missing: -1,
    writes: [] as URL[],
    collections: new Map<string, { title: string; keys: string[] }>(),
    extraEpisodes: [] as number[][],
  };
}

const token = "test-token-must-stay-on-server";
const auditFile = "never-expose-Cafe\u0301.mkv";
const webhookToken = "mock-tautulli-secret";
const sonarrToken = "mock-import-key";
const rescanToken = "mock-rescan-key";

const test = base.extend<{site: Site; selectAnimation: boolean; mappingCache: boolean; localMedia: boolean; auditMedia:boolean; unlistedMedia:boolean}>({
  selectAnimation: [false, {option:true}],
  mappingCache: [false, {option:true}],
  auditMedia: [false,{option:true}],
  unlistedMedia: [false,{option:true}],
  localMedia: [false, {option:true}],
  site: async ({page, selectAnimation, mappingCache, localMedia, auditMedia, unlistedMedia}, use) => {
    const mock = mockState();
    const {writes, collections, extraEpisodes} = mock;
    const dir = mkdtempSync(join(tmpdir(), "seiten-test-"));
    const db = join(dir, "test.sqlite");
    const blocked: string[] = [];
    const plex = createServer((req, res) => {
      if (/^https?:/i.test(req.url!)) {
        blocked.push(new URL(req.url!).hostname);
        res.writeHead(403).end();
        return;
      }
      const url = new URL(req.url!, "http://localhost");
      if (req.headers["x-plex-token"] !== token || url.searchParams.has("X-Plex-Token")) {
        res.writeHead(401).end();
        return;
      }
      function send(data: object) {
        res.writeHead(200, { "content-type": mock.html ? "text/html; charset=UTF-8" : "application/json" });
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
            offset === 0 ? { ratingKey: "11", ...mock.series, ...(mock.showGuid && {guid: mock.showGuid}), ...(mock.showEdition && {editionTitle:mock.showEdition}), Genre: [{tag:"Action"},{tag:"Slice of Life"},{tag:"Adventure"}], thumb: "/library/metadata/11/thumb/700" }
              : { ratingKey: "12", ...(mock.publicSeriesId && {guid:"plex://show/abcdefabcdefabcdefabcdef",Guid:[{id:"tvdb://"+mock.publicSeriesId},{id:"https://secret.invalid/token"}]}), ...(mock.disputed ? {year:2005,title:"Basilisk"} : mock.supplementalId ? {year:2024,title:"Chained Soldier"} : {title: mock.changedEdition?"Another edition":"Unlisted Show"}), Genre: [{tag:"Slice of Life"},{tag:"Action"}], Country: [{tag:selectAnimation?"USA":"Japan"}], thumb: "/library/collections" },
          ] });
        }
        case "/library/metadata/11/thumb/700":
          res.writeHead(200, {"content-type": "image/png"});
          res.end(Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=", "base64"));
          return;
        case "/library/metadata/11/allLeaves":
        case "/library/metadata/12/allLeaves":
          return paged([
            mock.disputed ? [5, 1, 10] : [5, 2, 1], [2, 1, 2], [3, 1, 3], [4, 1, 4], [1, 1, 1], [0, 0, 1],
            ...extraEpisodes,
          ].filter(([absolute]) => absolute !== mock.missing).map(([absolute, parentIndex, index]) => ({
            ratingKey: String(100 + absolute), parentIndex, index,
            title: absolute ? "Episode " + absolute : "Special",
            ...(absolute > 0 && absolute <= 5 && {originallyAvailableAt: mock.series.year + "-01-0" + absolute}),
            ...(mock.episodeGuid && absolute === 1 && {Guid:[{id:mock.episodeGuid}]}),
            ...(mock.wrongParent && {grandparentRatingKey:"42"}),
            ...mock.metadata.get(absolute),
            ...(mock.episodeIds && url.pathname==="/library/metadata/12/allLeaves" &&
               url.searchParams.get("includeGuids")==="1" && {
                 originallyAvailableAt:"2024-02-12",
                 Guid:[{id:"tvdb://"+(absolute===5 && mock.supplementalId || 3000+absolute)},{id:"tmdb://"+(4000+absolute)}],
               }),
            ...(absolute === 1 && {Media: [{
              videoResolution: "1080", width: 1920, height: 1080, videoCodec:"h264",
              audioCodec:"aac", audioChannels:2, bitrate:4210, container:"mkv",
              Part:[{file:"/private/path/episode.mkv", size:536870912, Stream:[
                {streamType:2, language:"Japanese", codec:"aac", channels:2},
                {streamType:3, language:"English", codec:"srt"},
              ]}],
            }]}),
            ...(mock.auditParts && absolute===1 && url.pathname==="/library/metadata/12/allLeaves" &&
                {Media:[{id:3,Part:[{id:4,file:"/mapped/shows/never-expose-Café.mkv",size:statSync(join(media,names[0])).size}]}]}),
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
          collections.set(ratingKey, {title, keys: uriKeys().filter(key => key !== mock.omitKey)});
          return send({ librarySectionID: mock.wrongCreateSection ? "3" : "2",
            Metadata: [{ratingKey, title, type: "collection", subtype: "episode"}] });
        }
        default:
          res.writeHead(404).end();
      }
    });
    // Refuse all outbound HTTPS and count AniList attempts without contacting it.
    plex.on("connect", (request, socket) => {
      if (request.url === "graphql.anilist.co:443") mock.aniListAttempts++;
      else blocked.push(request.url?.split(":")[0] ?? "unknown");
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
    const mappings = join(dir, "rules.json");
    writeFileSync(mappings, JSON.stringify({version: 1, rules: [
      {provider: "tvdb", entry: "78857", order: "aired", season: 2,
       start: 1, end: 2, kind: "range", guide: "naruto", target: 5},
    ]}));
    const cache = join(dir, "public-mappings-v1.json");
    if (mappingCache) {
      writeFileSync(cache, JSON.stringify({
        generated:"2026-12-13T15:20:06Z", digests:["a","b","c"],
        series:{132:79076,8550:79076,456:123,8142:247231},
        spans:{
          247231:["anilist","anidb"].map(provider=>({provider,entry:provider==="anilist"?10033:8142,
            season:1,first:1,last:49,target:1,exact:false})),
          79076:[{provider:"anidb",entry:132,season:1,first:1,last:4,target:1,exact:false},
                 {provider:"anilist",entry:100,season:1,first:1,last:4,target:1,exact:false},
                 {provider:"anidb",entry:8550,season:2,first:1,last:5,target:1,exact:false}],
          123:["anilist","anidb"].map(provider=>({provider,entry:provider==="anilist"?111:456,
            season:1,first:1,last:4,target:1,exact:false})),
        },
      }));
    }
    const media = join(realpathSync(dir), "private-directory");
    const names = [auditMedia ? auditFile : "never-expose.mkv", "example.ass", "staging.mp4.part"];
    if (unlistedMedia) {
      names.push("hidden-name OVA.mkv", "hidden-name S02E11.mkv", "hidden-name NCED1.mkv",
        ...Array.from({length:7},(_,i)=>`hidden-name ${i}.mkv`));
    }
    if (localMedia) {
      mkdirSync(media);
      for (const name of names.slice(1)) writeFileSync(join(media,name), "test");
      execFileSync("ffmpeg",["-v","error","-f","lavfi","-i","color=s=64x48:d=0.2","-c:v","mpeg4",join(media,names[0])]);
      for (const name of names) utimesSync(join(media,name), 1, 1);
    }
    const app = spawn(resolve("../target/debug/server"), [], {
      cwd: dir, stdio: ["ignore", "ignore", "inherit"],
      env: {
        ...(selectAnimation && {PLEX_LIBRARIES:"2"}),
        PATH: process.env.PATH, HOME: dir, LEPTOS_SITE_ADDR: address,
        LEPTOS_SITE_ROOT: resolve("../target/site"), LEPTOS_OUTPUT_NAME: "seiten",
        HTTP_PROXY: mockUrl, HTTPS_PROXY: mockUrl, NO_PROXY: "127.0.0.1",
        SEITEN_EPISODE_MAPPINGS: mappings,
        ...(localMedia && {SONARR_WEBHOOK_TOKEN:sonarrToken, SEITEN_RESCAN_TOKEN:rescanToken, SEITEN_MEDIA_ROOTS: JSON.stringify([{id:"anime", path:media, probe:!unlistedMedia, on_library_change:true, sonarr:[{instance:"fixture",prefix:"/imported"}], hash_mib_per_second:8, ed2k:true,...(auditMedia && {plex:[{instance:"machine1",library:"2",prefix:"/mapped/shows"}]})}])}),
        ...(mappingCache && {SEITEN_MAPPING_CACHE:dir}),
        DATABASE_URL: "sqlite://" + db + "?mode=rwc",
        RECOMMENDATION_TTL_SECONDS: "1200", TAUTULLI_WEBHOOK_TOKEN: webhookToken,
        ...((!localMedia || auditMedia) && {PLEX_URL: mockUrl, PLEX_TOKEN: token}),
      },
    });
    const errors: string[] = [];
    page.on("pageerror", e => errors.push(e.message));
    try {
      const host = "http://" + address;
      await page.route("**/*", route => {
        const url = new URL(route.request().url());
        if (url.origin === host || (url.protocol === "https:" && url.hostname.endsWith(".anilist.co"))) {
          return route.continue();
        }
        blocked.push(url.hostname);
        return route.abort();
      });
      await expect.poll(async () => {
        if (app.exitCode !== null) throw new Error("Isolated app exited");
        return page.request.get(host).then(r => r.ok()).catch(() => false);
      }).toBe(true);
      execFileSync("sqlite3", [db, `
        INSERT INTO series(id,slug,title,last_fetched) VALUES
          (randomblob(16),'naruto','Naruto',strftime('%Y-%m-%dT%H:%M:%SZ','now'));
        UPDATE series SET poster_url='https://old-art.invalid/cover.jpg';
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
        // Seed title + airdate evidence for the five original guide entries.
        // Leave explicit disagreement fixtures and missing records untouched.
        execFileSync("sqlite3", [db, `
          UPDATE episodes SET airdate='${mock.series.year}-01-0'||substr(title,-1)
            WHERE airdate IS NULL AND title GLOB 'Episode [1-5]';
        `]);
        await button("Sync Plex").click();
        await expect(page.getByRole("status")).toContainText("Synced 2 series");
      };
      await use({host, db, mockUrl, button, nav, sync, mock});
      expect(errors).toEqual([]);
      expect(blocked).toEqual([]);
    } finally {
      if (app.exitCode === null) {
        const done = once(app,"exit");
        app.kill();
        await done;
      }
      plex.close();
      for (const suffix of ["","-journal","-shm","-wal"]) rmSync(db+suffix, {force:true});
      rmSync(mappings, {force:true});
      if (mappingCache) rmSync(cache,{force:true});
      if (localMedia) {
        for (const name of names) rmSync(join(media,name));
        rmdirSync(media);
      }
      rmdirSync(dir);
    }
  },
});

test.use({ timezoneId: "America/Los_Angeles" });

test("collection export rechecks series, episode and parent identifiers before writing", async ({page,site})=>{
  const {mock, sync, nav, button} = site;
  mock.showGuid = "plex://show/abcdefabcdefabcdefabcdef";
  mock.episodeGuid = "tvdb://9001";
  await sync();
  await nav("Library").click();
  await page.locator(".card").filter({hasText:"Naruto"}).click();
  const create = button("Create Plex collection");
  const status = page.getByRole("status");
  mock.showGuid = "plex://show/ffffffffffffffffffffffff";
  await create.click();
  await expect(status).toContainText("identifiers changed");
  mock.showGuid = "plex://show/abcdefabcdefabcdefabcdef";
  mock.wrongParent = true;
  await create.click();
  await expect(status).toContainText("unexpected data");
  mock.wrongParent = false;
  mock.showEdition = "Extended";
  await create.click();
  await expect(status).toContainText("identifiers changed");
  mock.showEdition = "";
  mock.episodeGuid = "tvdb://9002";
  await create.click();
  await expect(create).toBeEnabled();
  await expect(status).toContainText("identifiers changed");
  expect(mock.writes).toHaveLength(0);
  mock.episodeGuid = "tvdb://9001";
  mock.wrongCreateSection = true;
  await create.click();
  await expect(status).toContainText("incomplete collection");
  expect(mock.writes).toHaveLength(1);
});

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
  await expect(page.locator("li")).toHaveCount(3);
  await expect(button(/^Collection/)).toHaveAttribute("aria-pressed","true");
  const episodeTitles = page.locator(".episode-row strong");
  const episodeNumbers = page.locator(".episode-row .number");
  await expect(episodeTitles).toHaveText(["Episode 5", "Episode 2", "Episode 1"]);
  await expect(episodeNumbers).toHaveText(["S02 E01 (5)", "S01 E02 (2)", "S01 E01 (1)"]);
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
  for (const [name, count] of [["Canon",2],["Mixed",1],["Filler",1],["Unknown",2],["All",6]] as const) {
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
  await expect(page.getByRole("status")).toContainText("Created Plex collection “Naruto · Canon (Seiten)” with 3 episodes");
  expect(writes[0].pathname).toBe("/library/collections");
  expect(writes[0].searchParams.get("sectionId")).toBe("2");
  expect(writes[0].searchParams.get("uri")).toBe("server://machine1/com.plexapp.plugins.library/library/metadata/101,102,105");
  expect(writes[0].searchParams.get("type")).toBe("4");
  expect(writes[0].searchParams.get("smart")).toBe("0");
  await createCollection.click();
  await expect(page.getByRole("status")).toContainText("already up to date");
  expect(writes).toHaveLength(1);
  await nav("Guides").click();
  await expect(page.getByRole("button",{name:"Save guide"})).toHaveCount(0);
  await expect(page.getByPlaceholder(/url or slug/i)).toHaveCount(0);
  const guide = page.locator(".grid .card").first();
  await expect(guide.locator("img")).toHaveAttribute("src","/posters/11");
  await guide.click();
  await expect(button("Refresh guide")).toHaveCount(0);
  await expect(episodeNumbers).toHaveText(["EP 01", "EP 02", "EP 05"]);
  await createCollection.click();
  await expect(page.getByRole("status")).toContainText("already up to date");
  expect(writes).toHaveLength(1);
  await page.setViewportSize({ width: 375, height: 812 });
  await page.reload({waitUntil:"networkidle"});
  await expect(page.getByRole("status")).toHaveCount(0);
  await expect(page.locator("li")).toHaveCount(3);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(375);
  await page.locator("nav").getByText("Library").click();
  // More than one write and read page. Keep the previous collection intact.
  for (let n = 6; n <= 205; n++) {
    extraEpisodes.push([n, 2, n - 4]);
    mock.metadata.set(n, {originallyAvailableAt:"2002-02-01"});
  }
  execFileSync("sqlite3", [db, `
    WITH guide(n) AS (VALUES ${extraEpisodes.map(([n]) => `(${n})`).join(",")})
    INSERT INTO episodes(id,show_id,episode_num,episode_type,title,airdate)
    SELECT randomblob(16),series.id,n,'canon','Episode ' || n,'2002-02-01' FROM guide,series;
    UPDATE source_episode SET available=0 WHERE entry_id IN
      (SELECT id FROM source_entry WHERE provider='animefillerlist' AND external_key='naruto');
  `]);
  await button("Sync Plex").click();
  await expect(page.getByRole("status")).toContainText("1 matched");
  await page.locator(".card").filter({hasText: "Naruto"}).click();
  await createCollection.click();
  await expect(page.getByRole("status")).toContainText("Created Plex collection “Naruto · Canon (Seiten) 2” with 203 episodes");
  expect(collections.get("50")!.keys).toEqual(["101", "102", "105"]);
  expect(collections.get("51")!.keys).toEqual(["101", "102", "105", ...extraEpisodes.map(([n]) => String(100 + n))]);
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
  expect(collections.get("52")!.keys).toEqual(["101", "102", "105", ...extraEpisodes.slice(0, -1).map(([n]) => String(100 + n))]);
  // Losing a seed member must stop the export before the first append.
  const before = writes.length;
  mock.omitKey = "101";
  await createCollection.click();
  await expect.poll(() => collections.get("53")?.keys.length).toBe(99);
  await expect(createCollection).toBeEnabled();
  await expect(page.getByRole("status")).toContainText("incomplete collection");
  expect(writes.slice(before).map(url => url.pathname)).toEqual(["/library/collections"]);
  expect(collections.get("51")!.keys).toEqual(saved);
});

test("failed sync preserves saved library and manual guide links survive resync", async ({ page, site }) => {
  const { button, nav, mock, sync, db } = site;
  const query = (sql: string) => execFileSync("sqlite3", [db, sql], {encoding:"utf8"}).trim();
  const sourceIds = () => query(`
    SELECT s.id FROM source_episode s JOIN source_entry e ON s.entry_id=e.id
    WHERE e.provider='plex' AND e.library='2' AND s.source_key='101' AND s.available=1
    ORDER BY e.external_key`).split("\n");
  const pinnedRule = () => query(`
    SELECT r.id FROM current_guide c JOIN mapping_rule r ON r.id=c.rule_id
    JOIN source_entry e ON e.id=c.entry_id
    WHERE e.provider='plex' AND e.external_key='12' AND r.origin='manual'`);
  await sync();
  // The mock intentionally reuses episode keys across two different shows.
  const before = sourceIds();
  expect(new Set(before).size).toBe(2);
  await nav("Library").click();
  const createCollection = button("Create Plex collection");
  mock.html = true;
  await button("Sync Plex").click();
  await expect(page.getByRole("status")).toContainText("unexpected data");
  expect(sourceIds()).toEqual(before);
  mock.html = false;
  mock.fail = true;
  await button("Sync Plex").click();
  await expect(page.getByRole("status")).toContainText("Plex rejected");
  expect(sourceIds()).toEqual(before);
  await page.reload({waitUntil:"networkidle"});
  await expect(page.locator(".card")).toHaveCount(2);
  await page.locator(".card").filter({hasText:"Unlisted"}).click();
  await expect(createCollection).toBeDisabled();
  const picker = page.getByLabel("Saved guide",{exact:true});
  await expect(picker.locator("option")).toHaveCount(2);
  await picker.selectOption("naruto");
  const linkRequest = page.waitForRequest(request=>request.url().includes("/api/link_saved_guide"));
  await button("Link guide").click();
  const endpoint = (await linkRequest).url();
  await expect(page.locator("li")).toHaveCount(3);
  await expect(createCollection).toBeEnabled();
  const rejected = await page.request.post(endpoint,{form:{input:"https://example.org/shows/naruto",show:"12"}});
  expect(rejected.ok()).toBe(false);
  expect(await rejected.text()).toContain("Choose a saved guide");
  const manual = pinnedRule();
  expect(manual).not.toBe("");
  mock.fail = false;
  await page.locator("nav").getByText("Library").click();
  await sync();
  await expect(page.getByRole("status")).toContainText("2 matched");
  expect(pinnedRule()).toBe(manual);
  expect(sourceIds()).toEqual(before);
  await page.reload({waitUntil:"networkidle"});
  await page.locator(".card").filter({hasText:"Unlisted"}).click();
  await expect(page.locator(".episode-row .number")).toHaveText(["S02 E01 (5)", "S01 E02 (2)", "S01 E01 (1)"]);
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

test("startup keeps reviewed positions pending until guide evidence arrives", async ({site}) => {
  const pending = () => execFileSync("sqlite3", [site.db, `
    SELECT count(*) FROM source_episode s JOIN current_identity c ON c.source_episode_id=s.id
      JOIN identity_decision d ON d.id=c.decision_id
    WHERE s.key_kind='provider_position' AND s.available=1 AND d.reason='missing_target';
  `], {encoding:"utf8"}).trim();
  expect(pending()).toBe("2");
  await site.sync();
  // Publishing the saved guide resolves 5. The absent episode 6 stays pending.
  expect(pending()).toBe("1");
  expect(execFileSync("sqlite3", [site.db, `
    SELECT pos.number FROM source_episode s JOIN current_identity c ON c.source_episode_id=s.id
      JOIN identity_decision d ON d.id=c.decision_id JOIN episode_position pos ON pos.source_episode_id=s.id
    WHERE s.key_kind='provider_position' AND s.available=1 AND d.state='confirmed';
  `], {encoding:"utf8"}).trim()).toBe("1");
  expect(site.mock.writes).toEqual([]);
});

test("Bleach continuation keeps primary guide and exports confirmed canon and mixed", async ({page,site})=>{
  const {button,nav,mock,sync,db}=site;
  mock.series = {title:"Bleach", year:2004};
  mock.extraEpisodes.push([301,17,1],[314,17,14],[341,17,41],[350,17,50]);
  execFileSync("sqlite3",[db,`
    UPDATE series SET slug='bleach',title='Bleach',anidb_id=2369;
    INSERT INTO series(id,slug,title,last_fetched,anidb_id) VALUES
    (randomblob(16),'bleach-thousand-year-blood-war','Thousand-Year Blood War',strftime('%Y-%m-%dT%H:%M:%SZ','now'),15449);
    WITH guide(n,kind,t) AS (VALUES(1,'canon','Episode 301'),(14,'anime_canon','Episode 314'),
    (41,'mixed','Episode 341'),(50,'canon','Different episode'))
    INSERT INTO episodes(id,show_id,episode_num,episode_type,title)
    SELECT randomblob(16),series.id,n,kind,t FROM guide,series WHERE series.slug!='bleach';
  `]);
  await sync();
  await nav("Library").click();
  const open=()=>page.locator(".card").filter({hasText:"Bleach"}).click();
  await open();
  await page.getByText("Season guides",{exact:true}).click();
  await expect(page.getByLabel("Plex season")).toHaveValue("17");
  await expect(page.getByLabel("Season guide",{exact:true})).toHaveValue("bleach-thousand-year-blood-war");
  await button("Link season").click();
  await expect(page.getByRole("status")).toContainText("Linked season 17");
  await expect(page.getByText("Matched guide · bleach",{exact:true})).toBeVisible();
  await button(/^All/).click();
  await expect(page.locator(".episode-row .number")).toContainText(["S17 E50","S17 E41 (41)","S17 E14 (14)","S17 E01 (1)","S01 E01 (1)"]);
  await expect(page.locator(".episode-row").first()).toContainText("Unknown");
  await expect(page.locator(".exports")).toContainText("6 eligible episodes");
  await nav("Library").click();
  await sync();
  await open();
  await button(/^Mixed/).click();
  await button("Create Plex collection").click();
  await expect(page.getByRole("status")).toContainText("with 6 episodes");
  expect(mock.collections.get("50")!.keys).toEqual(["101","102","105","401","414","441"]);
  await page.setViewportSize({width:375,height:812});
  await page.locator("summary").filter({hasText:"Season guides"}).click();
  await expect(page.getByText("Season 17 · Thousand-Year Blood War")).toBeVisible();
  expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBeLessThanOrEqual(375);
  // A wrong offset must leave the saved assignment and its collection intact.
  await page.getByLabel("Plex season").fill("17");
  await page.getByLabel("Guide starts at").fill("2");
  await page.getByLabel("Season guide",{exact:true}).selectOption("bleach-thousand-year-blood-war");
  await button("Link season").click();
  await expect(page.getByRole("status")).toContainText("Kept the previous link");
  await page.getByRole("link", {name:"Season 17 · Thousand-Year Blood War"}).click();
  await expect(page.locator(".exports")).toContainText("6 eligible episodes across all guides");
  await nav("Library").click();
  await open();
  await page.locator("summary").filter({hasText:"Season guides"}).click();
  await button("Remove season 17").click();
  await expect(page.locator(".exports")).toContainText("3 eligible episodes");
  expect(mock.writes).toHaveLength(1);
});

test("Hunter review separates date shifts from title exceptions and survives sync", async ({page, site}) => {
  const {button, nav, mock, sync, db} = site;
  mock.series = {title:"Hunter x Hunter", year:2011};
  mock.metadata.set(137, {originallyAvailableAt:"2014-07-08"});
  mock.metadata.set(142, {title:"Needles x And x Debt", originallyAvailableAt:"2014-08-12"});
  mock.metadata.set(148, {originallyAvailableAt:"2014-09-23"});
  mock.extraEpisodes.push([137,3,1], [142,3,6], [148,3,12]);
  execFileSync("sqlite3", [db, `
    UPDATE series SET slug='hunter-x-hunter', title='Hunter × Hunter (2011)', anidb_id=8550;
    WITH g(n,t,d) AS (VALUES(137,'Episode 137','2014-07-09'),(142,'Needle × And × Debt','2014-08-13'),
      (148,'Episode 148','2014-09-24'))
    INSERT INTO episodes(id,show_id,episode_num,episode_type,title,airdate)
    SELECT randomblob(16),series.id,n,'canon',t,d FROM g,series;
  `]);
  await sync();
  await nav("Library").click();
  const open = () => page.locator(".card").filter({hasText:"Hunter x Hunter"}).click();
  await open();
  await page.getByText("Matched guide · hunter-x-hunter").click();
  await page.getByLabel("Saved guide",{exact:true}).selectOption("hunter-x-hunter");
  await button("Link guide").click();
  const review = page.locator("summary").filter({hasText:"Episode review"});
  await expect(review).toContainText("3 pending");
  if (!await page.locator(".episode-reviews[open]").count()) await review.click();
  await expect(page.locator(".episode-reviews")).toContainText("Needle × And × Debt");
  await button("Confirm 2 matching titles").click();
  await expect(review).toContainText("1 pending");
  await button(/^All/).click();
  await expect(page.locator(".episode-row .number")).toHaveText(["S03 E12 (148)","S03 E06","S03 E01 (137)","S02 E01 (5)","S01 E04 (4)","S01 E03 (3)","S01 E02 (2)","S01 E01 (1)","S00 E01"]);
  if (!await page.locator(".episode-reviews[open]").count()) await review.click();
  await expect(button("Confirm S03 E06")).toBeVisible();
  await button("Confirm S03 E06").click();
  await expect(review).toContainText("3 confirmed");
  await nav("Library").click();
  await sync();
  await open();
  await button("Create Plex collection").click();
  await expect(page.getByRole("status")).toContainText("with 6 episodes");
  expect(mock.collections.get("50")!.keys).toEqual(["101","102","105","237","242","248"]);
  await page.setViewportSize({width:375,height:812});
  if (!await page.locator(".episode-reviews[open]").count()) await review.click();
  expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBeLessThanOrEqual(375);
  await button("Undo S03 E06").click();
  await expect(review).toContainText("1 pending");
  await expect(page.locator(".exports")).toContainText("5 eligible episodes");
  expect(mock.writes).toHaveLength(1);
});

test("Shippuden review explains reused titles and keeps filler out of the collection", async ({page, site}) => {
  const {button, nav, mock, sync, db} = site;
  mock.series = {title:"Naruto Shippuden", year:2007};
  mock.extraEpisodes.push([149,7,6], [258,12,16], [260,12,18], [450,20,19]);
  mock.metadata.set(149, {title:"Parting", originallyAvailableAt:"2010-02-25"});
  mock.metadata.set(258, {title:"Rivals", originallyAvailableAt:"2012-04-12"});
  mock.metadata.set(260, {title:"Parting", originallyAvailableAt:"2012-04-26"});
  mock.metadata.set(450, {title:"Rivals", originallyAvailableAt:"2016-02-25"});
  execFileSync("sqlite3", [db, `
    UPDATE series SET slug='naruto-shippuden', title='Naruto Shippuden', anidb_id=4880;
    WITH g(n,t,d) AS (VALUES(149,'Separation','2010-02-25'), (258,'Rivals','2012-04-12'),
      (260,'Parting','2012-04-26'), (450,'Rival','2016-02-25'))
    INSERT INTO episodes(id,show_id,episode_num,episode_type,title,airdate)
    SELECT randomblob(16),series.id,n,'filler',t,d FROM g,series;
  `]);
  await sync();
  await nav("Library").click();
  const open = () => page.locator(".card").filter({hasText:"Naruto Shippuden"}).click();
  await open();
  await page.getByText("Matched guide · naruto-shippuden").click();
  await page.getByLabel("Saved guide",{exact:true}).selectOption("naruto-shippuden");
  await button("Link guide").click();
  const summary = page.locator(".episode-reviews summary");
  await expect(summary).toContainText("2 pending");
  await page.setViewportSize({width:375,height:812});
  await summary.click();
  await expect(page.locator(".episode-review")).toContainText(["guide 260. The airdate matches guide 149", "guide 258. The airdate matches guide 450"]);
  await expect(button(/matching titles/)).toHaveCount(0);
  expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBeLessThanOrEqual(375);
  await button("Confirm S07 E06").click();
  await expect(summary).toContainText("1 pending");
  if (!await page.locator(".episode-reviews[open]").count()) await summary.click();
  await button("Confirm S20 E19").click();
  await expect(summary).toContainText("2 confirmed");
  expect(mock.writes).toHaveLength(0);
  await page.setViewportSize({width:1280,height:800});
  await nav("Library").click();
  await sync();
  await open();
  await button(/^Filler/).click();
  await expect(page.locator(".episode-row .number")).toHaveText(["S20 E19 (450)","S12 E18 (260)","S12 E16 (258)","S07 E06 (149)","S01 E03 (3)"]);
  await button("Create Plex collection").click();
  await expect(page.getByRole("status")).toContainText("with 3 episodes");
  expect(mock.collections.get("50")!.keys).toEqual(["101","102","105"]);
});

test("Kai shows Japanese order and exports Mixed without the international filler", async ({page,site})=>{
  const {button,nav,mock,sync,db}=site;
  mock.series={title:"Dragon Ball Z Kai",year:2009};
  mock.extraEpisodes.push([104,2,3],[107,2,5],[166,2,60]);
  mock.metadata.set(104,{originallyAvailableAt:"2014-04-20"});
  mock.metadata.set(107,{originallyAvailableAt:"2014-05-04"});
  mock.metadata.set(166,{originallyAvailableAt:"2015-06-21"});
  execFileSync("sqlite3",[db,`
    UPDATE series SET slug='dragon-ball-z-kai', title='Dragon Ball Z Kai', anidb_id=6399;
    UPDATE episodes SET episode_num=99 WHERE episode_num=5;
    WITH g(n,d,k) AS (VALUES
      (101,'2017-01-21','filler'),(104,'2014-04-20','mixed'),
      (107,'2014-05-04','mixed'),(166,'2015-06-21','mixed'))
    INSERT INTO episodes(id,show_id,episode_num,episode_type,title,airdate)
      SELECT randomblob(16),series.id,n,k,'Episode '||n,d FROM g,series;
  `]);
  await sync();
  await nav("Library").click();
  await page.locator(".card").filter({hasText:"Dragon Ball Z Kai"}).click();
  await expect(page.getByText(/Season 2 · Japanese broadcast order/)).toBeVisible();
  await expect(page.locator(".episode-row .number")).toHaveText(["S02 E60 (166)","S02 E05 (107)","S02 E03 (104)","S02 E01 (99)","S01 E02 (2)","S01 E01 (1)"]);
  await button(/^Filler/).click();
  await button("Create Plex collection").click();
  await expect(page.getByRole("status")).toContainText("with 6 episodes");
  expect(mock.collections.get("50")!.keys).toEqual(["101","102","105","204","207","266"]);
});

test("One Piece review preserves the special and the episodes on both sides", async ({page,site}) => {
  const {button,nav,mock,sync,db}=site;
  mock.series={title:"One Piece",year:1999};
  mock.extraEpisodes.push([589,16,11],[590,0,39],[591,16,12],[592,16,13],[1169,23,14]);
  mock.metadata.set(589,{originallyAvailableAt:"2013-03-31"});
  mock.metadata.set(590,{title:"History's Strongest Collaboration vs. Glutton of the Sea (II)",originallyAvailableAt:"2013-04-07"});
  mock.metadata.set(591,{originallyAvailableAt:"2013-04-14"});
  mock.metadata.set(592,{originallyAvailableAt:"2013-04-21"});
  execFileSync("sqlite3",[db,`
    UPDATE series SET slug='one-piece', title='One Piece', anidb_id=69;
    WITH g(n,t,d,k) AS (VALUES
      (589,'Episode 589','2013-03-31','canon'),
      (590,'History''s Strongest Collaboration vs. Glutton of the Sea','2013-04-07','filler'),
      (591,'Episode 591','2013-04-14','canon'),
      (592,'Episode 592','2013-04-21','mixed'))
    INSERT INTO episodes(id,show_id,episode_num,episode_type,title,airdate)
    SELECT randomblob(16),series.id,n,k,t,d FROM g,series;
  `]);
  await sync();
  await nav("Library").click();
  const open = () => page.locator(".card").filter({hasText:"One Piece"}).click();
  await open();
  await page.getByText("Matched guide · one-piece").click();
  await page.getByLabel("Saved guide",{exact:true}).selectOption("one-piece");
  await button("Link guide").click();
  const summary = page.locator(".episode-reviews summary");
  await expect(summary).toContainText("1 pending");
  await summary.click();
  await expect(page.locator(".episode-review")).toContainText("Special · excluded from collections");
  await button("Confirm S00 E39").click();
  await expect(summary).toContainText("1 confirmed");
  await nav("Library").click();
  await sync();
  await open();
  await button(/^All/).click();
  await expect(page.locator(".episode-row .number")).toContainText(["S23 E14","S16 E13 (592)","S16 E12 (591)","S16 E11 (589)","S00 E39 (590)"]);
  await expect(page.locator(".episode-row").first()).toContainText("Unknown");
  await button(/^Filler/).click();
  await button("Create Plex collection").click();
  await expect(page.getByRole("status")).toContainText("with 6 episodes");
  expect(mock.collections.get("50")!.keys).toEqual(["101","102","105","689","691","692"]);
});

test.describe("explicit Plex section", () => {
  test.use({selectAnimation:true});
  test("includes animation outside the anime filter without inventing classifications", async ({page,site}) => {
    await site.sync();
    await site.nav("Library").click();
    await expect(page.locator(".card").filter({hasText:"Unlisted Show"})).toContainText("No eligible episodes");
    expect(site.mock.writes).toHaveLength(0);
  });
});

// The fixture starts on v16. Attach simulated historical evidence only after
// proving the same TVDB ID on a new installation carries no editorial claims.
function archiveFixture(db:string, disputed:boolean) {
  const row = disputed
    ? `'298175',2005,1,10,NULL,NULL,'{"explanation":"Historical recap dispute","guide":"https://example.org/guide","dissent":"https://example.org/review"}'`
    : "'10398389',2024,2,1,'Canon','https://www.animefillerguide.com/anime/mato-seihei-no-slave/',NULL";
  execFileSync("sqlite3", [db,`
    INSERT INTO legacy_record(tvdb,edition_year,season,number,kind,citation,conflict,rule_digest)
    VALUES (${row},'fixture');
    INSERT INTO legacy_episode(source_episode_id,decision_id,story_episode_id,revision_id,title,edition_year,tvdb)
    SELECT s.id,i.decision_id,b.story_episode_id,s.revision_id,e.title,e.edition_year,b.tvdb
    FROM episode_binding b JOIN source_episode s ON s.id=b.source_episode_id
    JOIN source_entry e ON e.id=s.entry_id JOIN current_identity i ON i.source_episode_id=s.id
    JOIN legacy_record r ON r.tvdb=b.tvdb;`]);
}

test("identifier preview is scoped, private, and reports changed series IDs once",async({page,site})=>{
  site.mock.episodeIds=true;
  site.mock.publicSeriesId=361140;
  await site.sync();
  site.mock.publicSeriesId=473467;
  await site.sync();
  await site.sync();
  await expect(site.button("Sync Plex")).toBeEnabled();
  await site.nav("Library").click();
  await page.locator(".card").filter({hasText:"Unlisted Show"}).click();
  await page.setViewportSize({width:375,height:780});
  const panel=page.locator(".provider-identity");
  await panel.getByText("Episode identifiers",{exact:true}).focus();
  await page.keyboard.press("Enter");
  await expect(panel).toContainText("Plex supplied public IDs for 6 episodes");
  await expect(panel).toContainText("361140 → 473467");
  await expect(panel.getByRole("link",{name:/TheTVDB 473467/})).toHaveAttribute("href","https://thetvdb.com/dereferrer/series/473467");
  await expect(panel).not.toContainText(/secret|abcdef|retired|merge confirmed/i);
  await panel.getByText("Compare episode order").click();
  await expect(panel).toContainText("tvdb 3005");
  expect(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth)).toBe(true);
  const sql=(q:string)=>execFileSync("sqlite3",[site.db,q],{encoding:"utf8"}).trim();
  const series = panel.getByText("Series · tvdb · Check identity");
  await series.press("Enter");
  await site.button("Dismiss identity review").click();
  await expect(panel.getByText("Series · tvdb · Dismissed")).toBeAttached();
  await panel.getByText("Series · tvdb · Dismissed").click();
  await site.button("Restore identity review").click();
  await series.click();
  await site.button("Confirm 473467").click();
  await panel.getByText("Series · tvdb · Saved match").click();
  await site.button("Undo match").click();
  await expect(series).toBeAttached();
  expect(sql("SELECT count(*) FROM provider_review_event")).toBe("4");
  expect(sql("SELECT count(*) FROM provider_snapshot")).toBe("3");
  expect(sql("SELECT count(*) FROM provider_check")).toBe("0");
  expect(sql("SELECT count(*) FROM plex_guid WHERE external_id LIKE '%secret%'")).toBe("0");
  expect(site.mock.writes).toHaveLength(0);
});

test("a new library with no guide or cache still syncs and offers local review", async ({page,site})=>{
  execFileSync("sqlite3",[site.db,"DELETE FROM episodes; DELETE FROM series;"]);
  site.mock.episodeIds=true;
  site.mock.series={title:"Unseen Animation",year:2025};
  await site.sync();
  await site.nav("Library").click();
  const card=page.locator(".card").filter({hasText:"Unlisted Show"});
  await expect(card).toContainText("No eligible episodes");
  await card.click();
  await expect(page.getByRole("button",{name:"Link guide"})).toHaveCount(0);
  await expect(page.locator(".episode-row").first()).toContainText("Unknown");
  await page.locator(".episode-row").first().click();
  await expect(page.getByLabel("Episode classification").first()).toBeVisible();
  await expect(site.button("Create Plex collection")).toBeDisabled();
  expect(site.mock.writes).toHaveLength(0);
});

test("disputed classification can be reviewed, survives sync and can be undone", async ({page,site}) => {
  site.mock.episodeIds = site.mock.disputed = true;
  site.mock.supplementalId = 298175;
  await site.sync();
  await expect(page.locator(".review-alert")).toHaveCount(0);
  archiveFixture(site.db,true);
  await page.reload();
  await site.nav("Library").click();
  await expect(page.locator(".review-alert")).toContainText("1 episode needs review");
  await page.locator(".review-alert").getByRole("link",{name:/Basilisk/}).click();
  await expect(page.locator(".episode-row")).toHaveCount(1);
  await expect(page.locator(".episode-row")).toContainText("S01 E10");
  await expect(page.locator(".label-editor")).toContainText("recap");
  await expect(site.button("Create Plex collection")).toBeDisabled();
  await page.setViewportSize({width:375,height:740});
  const label = page.getByLabel("Episode classification");
  expect(await page.evaluate(()=>document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
  await label.selectOption("Canon");
  await expect(page.locator(".label-editor")).toContainText("Included");
  await site.button("Save label").click();
  await expect(page.getByRole("status")).toContainText("Label saved");
  await expect(site.button("Create Plex collection")).toBeEnabled();
  expect(site.mock.writes).toHaveLength(0);
  await page.setViewportSize({width:1200,height:850});
  await site.nav("Library").click();
  await expect(page.locator(".review-alert")).toHaveCount(0);
  await site.sync();
  await page.reload();
  await page.locator(".card").filter({hasText:"Basilisk"}).click();
  await expect(page.locator(".episode-row")).toContainText("Canon");
  await site.button("Create Plex collection").click();
  await expect.poll(() => site.mock.collections.get("50")?.keys).toEqual(["105"]);
  await page.locator(".episode-row").click();
  await site.button("Reset label").click();
  await expect(site.button("Create Plex collection")).toBeDisabled();
  await expect(page.locator(".label-editor")).toContainText("recap");
  await site.nav("Library").click();
  await expect(page.locator(".review-alert")).toContainText("1 episode needs review");
});

test("supplemental guide uses exact IDs and rechecks them before export", async ({page,site}) => {
  site.mock.episodeIds = true;
  site.mock.supplementalId = 10398389;
  await site.sync();
  await site.nav("Library").click();
  const card = page.locator(".card").filter({hasText:"Chained Soldier"});
  await expect(card).toContainText("No eligible episodes");
  archiveFixture(site.db,false);
  await page.reload();
  await expect(card).toContainText("1 eligible");
  await card.click();
  await expect(page.locator(".episode-row")).toHaveCount(1);
  await expect(page.locator(".episode-row")).toContainText("S02 E01");
  await page.locator(".episode-row").click();
  await expect(page.getByRole("link",{name:/Classification source/})).toHaveAttribute("href", "https://www.animefillerguide.com/anime/mato-seihei-no-slave/");
  await expect(page.locator(".classification-note")).toContainText("4 regular episodes");
  site.mock.supplementalId++;
  await site.button("Create Plex collection").click();
  await expect(page.getByRole("status")).toContainText("identifiers changed");
  expect(site.mock.writes).toHaveLength(0);
  site.mock.supplementalId--;
  await site.button("Create Plex collection").click();
  await expect.poll(() => site.mock.collections.get("50")?.keys).toEqual(["105"]);
});

test("unknown episodes stay visible without a guide or a mapping cache", async ({page,site}) => {
  site.mock.episodeIds=true;
  await site.sync();
  await site.nav("Library").click();
  await page.locator(".card").filter({hasText:"Unlisted Show"}).click();
  await expect(page.locator(".episode-row")).toHaveCount(6);
  await expect(page.locator(".classification-note")).toContainText("Identified through Plex (5)");
  await expect(page.locator(".classification-note")).toContainText("5 regular episodes");
  await expect(page.locator(".classification-note")).toContainText("excluded from collections");
  await expect(site.button("Create Plex collection")).toBeDisabled();
  await page.setViewportSize({width:375,height:740});
  const row=page.locator(".episode-row").first();
  await row.focus();
  await row.press("Enter");
  await expect(page.locator(".media-files")).toContainText("Filler status unknown");
  await expect(page.locator(".media-files")).toContainText("Plex supplied a unique TVDB episode ID");
  await expect(row.locator(".number")).toHaveText("S02 E01");
  await row.press("Enter");
  const special=page.locator(".episode-row").filter({hasText:"S00 E01"});
  await expect(special.locator(".number")).toHaveText("S00 E01");
  await expect(special).toContainText("Unknown");
  await special.press("Enter");
  await expect(page.locator(".media-files")).toContainText("Special · excluded from collections");
  await expect(page.locator(".media-files")).toContainText("Plex supplied a unique TVDB episode ID");
  await expect(site.button("Create Plex collection")).toBeDisabled();
  expect(site.mock.writes).toHaveLength(0);
  expect(await page.evaluate(()=>document.documentElement.scrollWidth <= window.innerWidth)).toBe(true);
});

test.describe("provider evidence", () => {
  test.use({mappingCache:true});
  test("confirm a primary AniDB link without approving episode reviews", async ({page,site}) => {
    const {mock,db,sync,nav,button} = site;
    mock.series = {title:"Example",year:2015};
    // Only the three candidate titles have dates in this fixture.
    for (const n of [4,5]) mock.metadata.set(n, {originallyAvailableAt:null});
    for (const n of [1,2,3]) {
      mock.metadata.set(n, {originallyAvailableAt:`2015-01-0${n*2}`});
    }
    execFileSync("sqlite3",[db,`
      UPDATE series SET slug='example', title='Example';
      UPDATE episodes SET airdate='2015-01-0'||(episode_num*2-1);
      INSERT INTO anidb_titles VALUES(randomblob(16),132,4,'en','Example','example');
      INSERT INTO anidb_titles VALUES(randomblob(16),8550,1,'en','Example','example');
    `]);
    await sync();
    execFileSync("sqlite3",[db,`UPDATE plex_shows SET discovery='{"ids":[100]}' WHERE rating_key='11'`]);
    await page.reload({waitUntil:"networkidle"});
    await nav("Library").click();
    await page.locator(".card").filter({hasText:"Example"}).click();
    const link = button("Link AniDB 132");
    await expect(link).toBeVisible();
    await expect(page.locator(".episode-reviews")).toHaveCount(0);
    await link.click();
    const review = page.locator(".episode-reviews summary");
    await expect(review).toContainText("3 pending · 0 confirmed");
    await expect(link).toHaveCount(0);
    expect(execFileSync("sqlite3",[db,`
      SELECT anidb_id,anidb_series_id FROM series JOIN source_entry ON slug=external_key
        WHERE provider='animefillerlist' AND slug='example';
    `],{encoding:"utf8"}).trim()).toBe("132|132");
    expect(mock.writes).toHaveLength(0);
  });
  test("differing provider titles require individual approval and survive a resync", async ({page,site}) => {
    const {mock, db, sync, nav, button} = site;
    mock.series = {title:"Toriko", year:2011};
    for (const n of [1,2,3]) {
      mock.metadata.set(n, {title:`Translated ${n}`, originallyAvailableAt:`2011-04-0${n}`});
    }
    execFileSync("sqlite3", [db, `
      UPDATE series SET slug='toriko', title='Toriko', anidb_id=8142;
      UPDATE episodes SET airdate='2011-04-0'||episode_num WHERE episode_num<=3;
    `]);
    await sync();
    await nav("Library").click();
    const open = () => page.locator(".card").filter({hasText:"Toriko"}).click();
    await open();
    await page.getByText("Matched guide · toriko").click();
    await page.getByLabel("Saved guide",{exact:true}).selectOption("toriko");
    await button("Link guide").click();
    const panel = page.locator(".episode-reviews");
    await expect(panel.locator("summary")).toContainText("3 pending");
    await panel.locator("summary").click();
    await expect(panel.getByText("Different titles · same airdate · review individually")).toHaveCount(3);
    await expect(panel.locator("button.primary")).toHaveCount(0);
    await button("Confirm S01 E03").click();
    await expect(panel.locator("summary")).toContainText("2 pending · 1 confirmed");
    await nav("Library").click();
    await sync();
    await open();
    await expect(panel.locator("summary")).toContainText("2 pending · 1 confirmed");
    await panel.locator("summary").click();
    await button("Undo S01 E03").click();
    await expect(panel.locator("summary")).toContainText("3 pending · 0 confirmed");
    await expect(page.locator(".exports")).toContainText("1 eligible episodes");
    expect(mock.writes).toHaveLength(0);
  });
  test("review numbered parts on the same date and export only confirmed stories", async ({page, site}) => {
    const {mock, db, sync, nav, button} = site;
    mock.series = {title:"Example", year:2015};
    for (const n of [1,2,3,4]) {
      mock.metadata.set(n, {title:`Journey (${n})`, originallyAvailableAt:`2015-01-0${n}`});
    }
    execFileSync("sqlite3", [db, `
      UPDATE series SET slug='example', title='Example', anidb_id=132;
      UPDATE episodes SET title='Journey, Part '||episode_num, airdate='2015-01-0'||episode_num
        WHERE episode_num<=4;
    `]);
    await sync();
    await nav("Library").click();
    await page.locator(".card").filter({hasText:"Example"}).click();
    await page.getByText("Matched guide · example").click();
    await page.getByLabel("Saved guide",{exact:true}).selectOption("example");
    await button("Link guide").click();
    const review = page.locator(".episode-reviews summary");
    await expect(review).toContainText("3 pending");
    await review.click();
    await expect(page.getByText("Matching part number · same airdate")).toHaveCount(3);
    await expect(page.locator(".episode-reviews")).not.toContainText("Journey (4)");
    const eligibility = page.locator(".exports");
    await expect(eligibility).toContainText("1 eligible episodes");
    await button("Confirm 3 numbered titles").click();
    await expect(review).toContainText("3 confirmed");
    await expect(eligibility).toContainText("3 eligible episodes");
    await button("Undo S01 E02").click();
    await expect(review).toContainText("1 pending · 2 confirmed");
    await expect(eligibility).toContainText("2 eligible episodes");
    expect(mock.writes).toHaveLength(0);
  });
  test("review a later season and show unconfirmed identities without changing filler status",async ({page,site})=>{
    const {mock,db,sync,nav,button}=site;
    mock.series={title:"Example",year:2015};
    mock.extraEpisodes.push([7,2,3],[8,2,4]);
    mock.metadata.set(5,{originallyAvailableAt:"2016-01-02"});
    mock.metadata.set(7,{originallyAvailableAt:"2016-01-16"});
    mock.metadata.set(8,{originallyAvailableAt:"2016-01-23"});
    execFileSync("sqlite3",[db,`
      UPDATE series SET slug='example', title='Example', anidb_id=132;
      UPDATE episodes SET airdate='2016-01-01' WHERE episode_num=5;
      WITH g(n,d) AS (VALUES (7,'2016-01-15'),(8,'2016-01-22'))
      INSERT INTO episodes(id,show_id,episode_num,title,airdate,episode_type)
        SELECT randomblob(16),id,n,'Episode '||n,d,'canon' FROM series,g;
      INSERT INTO anidb_titles VALUES(randomblob(16),456,1,'en','Unlisted Show','unlisted show');
    `]);
    await sync();
    await nav("Library").click();
    const open=()=>page.locator(".card").filter({hasText:"Example"}).click();
    await open();
    await page.getByText("Matched guide · example").click();
    await page.getByLabel("Saved guide",{exact:true}).selectOption("example");
    await button("Link guide").click();
    const review=page.locator(".episode-reviews summary");
    await expect(review).toContainText("3 pending");
    await review.click();
    await button("Confirm 3 matching titles").click();
    await expect(review).toContainText("3 confirmed");
    await nav("Library").click();
    await sync();
    await open();
    await expect(review).toContainText("3 confirmed");
    await expect(page.locator(".exports")).toContainText("5 eligible episodes");
    await review.click();
    await button("Undo S02 E03").click();
    await expect(review).toContainText("1 pending");
    await expect(page.locator(".exports")).toContainText("4 eligible episodes");
    execFileSync("sqlite3",[db,`UPDATE plex_shows SET discovery='{"ids":[111]}' WHERE rating_key='12'`]);
    await nav("Library").click();
    await page.locator(".card").filter({hasText:"Unlisted Show"}).click();
    await expect(page.locator(".classification-note")).toContainText("AniDB matches (4)");
    const row=page.locator(".episode-row").filter({hasText:"S01 E03"});
    await expect(row).toContainText("Unknown");
    await expect(row.locator(".number")).toHaveText("S01 E03");
    await row.click();
    await expect(page.locator(".media-files")).toContainText("series 456, episode 3 · unconfirmed");
    await expect(button("Create Plex collection")).toBeDisabled();
    expect(mock.writes).toHaveLength(0);
  });
});

test("a missing series start date cannot relink a remake to an older cached guide",async ({site})=>{
  const {mock,db,sync}=site;
  mock.series={title:"Rurouni Kenshin",year:2023};
  execFileSync("sqlite3",[db,`
    UPDATE series SET title='Rurouni Kenshin', slug='original', start_date=NULL;
    UPDATE episodes SET airdate='1996-01-10' WHERE episode_num=1;
  `]);
  await sync();
  const linked=()=>execFileSync("sqlite3",[db,"SELECT coalesce(slug,'unlinked') FROM plex_shows WHERE rating_key='11'"]).toString().trim();
  expect(linked()).toBe("unlinked");
  execFileSync("sqlite3",[db,`
    INSERT INTO series(id,title,slug,last_fetched) VALUES(randomblob(16),'Rurouni Kenshin (2023) (Meiji Kenkaku Romantan (2023))','remake',strftime('%Y-%m-%dT%H:%M:%SZ','now'));
    INSERT INTO episodes(id,show_id,episode_num,airdate,title,episode_type)
    SELECT randomblob(16),id,1,'2023-07-07','Episode 1','canon' FROM series WHERE slug='remake';
  `]);
  await sync();
  await expect.poll(linked).toBe("remake");
});

test.describe("local inventory", () => {
  test.use({localMedia:true});
  test("authorized library notifications reconcile only configured roots without Plex", async ({page,site})=>{
    const url=site.host+"/webhooks/tautulli/recently-added";
    const query=(sql:string)=>execFileSync("sqlite3",[site.db,sql],{encoding:"utf8"}).trim();
    expect((await page.request.post(url)).status()).toBe(401);
    expect(query("SELECT count(*) FROM scan_run")).toBe("0");
    for(let n=0;n<3;n++){
      const response=await page.request.post(url,{headers:{Authorization:"Bearer "+webhookToken},data:{path:"../downloads",hash:true}});
      expect(response.status()).toBe(202);
    }
    await expect.poll(()=>query("SELECT count(*) FROM scan_run WHERE outcome='complete'"),{timeout:10000}).toBe("1");
    expect(query("SELECT count(*) FROM media_location WHERE kind='video'")).toBe("1");
    expect(query("SELECT count(*) FROM hash_job")).toBe("0");
    expect(site.mock.scans).toBe(0);
  });
  test("scans from Settings without Plex and keeps paths private", async ({page, site}) => {
    const responses: Promise<string>[] = [];
    page.on("response", response => {
      if (response.url().includes("/api/")) responses.push(response.text().catch(() => ""));
    });
    await page.setViewportSize({width:320, height:740});
    await page.goto(site.host+"/settings",{waitUntil:"networkidle"});
    const section = page.locator("section").filter({hasText:"Local media"});
    await expect(section).toContainText("anime");
    await section.getByRole("button",{name:"Scan now"}).press("Enter");
    await expect(section).toContainText("1 video");
    await expect(section).toContainText("1 subtitle");
    execFileSync("sqlite3",[site.db,"UPDATE file_observation SET observed_at=observed_at-120"]);
    await section.getByRole("button",{name:"Scan now"}).press("Enter");
    await expect(section).toContainText("1 analyzed",{timeout:15000});
    await section.getByRole("button",{name:"Stream details"}).press("Enter");
    await expect(section).toContainText("64×48");
    await expect(section).toContainText("mpeg4");
    const query=(sql:string)=>execFileSync("sqlite3",[site.db,sql],{encoding:"utf8"}).trim();
    expect(query("SELECT count(*) FROM media_content")).toBe("0");
    await section.getByRole("button",{name:"Verify new"}).press("Enter");
    await expect(section).toContainText("BLAKE3 + ED2K");
    expect(query("SELECT count(*) FROM hash_job")).toBe("0");
    await section.getByRole("button",{name:"Start verification"}).press("Enter");
    await expect(section).toContainText("1 verified",{timeout:15000});
    expect(query("SELECT count(*) FROM observation_content")).toBe("1");
    await section.getByRole("button",{name:"Open file audit"}).press("Enter");
    await expect(section).toContainText("1 unlinked");
    await expect(section).toContainText("No Plex mapping");
    const digests=query("SELECT digest FROM media_content UNION ALL SELECT digest FROM media_digest").split("\n");
    expect(digests.map(d=>d.length)).toEqual([64,32]);
    await section.getByRole("button",{name:"Verify again"}).press("Enter");
    await section.getByRole("button",{name:"Go back"}).press("Enter");
    await expect(section.getByRole("button",{name:"Start verification"})).toHaveCount(0);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(320);
    await page.reload({waitUntil:"networkidle"});
    await expect(section).toContainText("1 video");
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(320);
    const content = [await page.content(), ...await Promise.all(responses)].join("");
    expect(content).not.toMatch(/private-directory|never-expose/);
    for (const digest of digests) expect(content).not.toContain(digest);
    expect(site.mock.scans).toBe(0);
    expect(site.mock.writes).toHaveLength(0);
  });
});

test.describe("file audit",()=>{
  test.use({localMedia:true,auditMedia:true});
  test("reads mapped parts on demand, reviews locally and retains evidence offline", async ({page,site})=>{
    site.mock.episodeIds=true;
    await site.sync();
    const query=(sql:string)=>execFileSync("sqlite3",[site.db,sql],{encoding:"utf8"}).trim();
    const ledger=()=>query("SELECT * FROM current_identity ORDER BY source_episode_id; SELECT * FROM classification_claim ORDER BY source_episode_id,revision_id;");
    const before=ledger();
    const responses:Promise<string>[]=[];
    page.on("response",r=>{if(r.url().includes("/api/"))responses.push(r.text().catch(()=>""));});
    await page.goto(site.host+"/settings",{waitUntil:"networkidle"});
    const section=page.locator("section").filter({hasText:"Local media"});
    const press=(name:string)=>section.getByRole("button",{name,exact:true}).press("Enter");
    await press("Scan now");
    await expect(section).toContainText("1 video");
    query("UPDATE file_observation SET observed_at=observed_at-120");
    await press("Scan now");
    await expect(section).toContainText("1 analyzed",{timeout:15000});
    await press("Verify new");
    await press("Start verification");
    await expect(section).toContainText("1 verified",{timeout:15000});
    const scans=site.mock.scans;
    await press("Open file audit");
    await expect(section).toContainText("1 unlinked");
    expect(site.mock.scans).toBe(scans);
    site.mock.auditParts=true;
    site.mock.changedEdition=true;
    await press("Compare with Plex");
    await expect(section).toContainText("Conflicts 1");
    await expect(section.getByRole("button",{name:"Accept link"})).toHaveCount(0);
    site.mock.changedEdition=false;
    await press("Compare with Plex");
    await expect(section).toContainText("Unlisted Show · S01E01");
    await expect(section).toContainText("Plex reports 1 of");
    await expect(section).toContainText("Unicode path match");
    expect(query("SELECT count(*) FROM media_link_decision")).toBe("0");
    site.mock.holdEpisodes=true;
    await press("Compare with Plex");
    await expect.poll(()=>Boolean(site.mock.releaseEpisodes)).toBe(true);
    query("UPDATE media_job SET state='offline'");
    site.mock.releaseEpisodes!();
    await expect(section).toContainText("Couldn’t complete the request");
    await expect(section.getByRole("button",{name:"Accept link"})).toHaveCount(0);
    expect(query("SELECT count(*) FROM media_audit")).toBe("2");
    query("UPDATE media_job SET state='idle'");
    await press("Compare with Plex");
    await press("Accept link");
    await expect(section).toContainText("1 reviewed story");
    await page.setViewportSize({width:320,height:740});
    await expect.poll(()=>page.evaluate(()=>document.documentElement.scrollWidth)).toBeLessThanOrEqual(320);
    site.mock.fail=true;
    await press("Compare with Plex");
    await expect(section).toContainText("Last known Plex claim");
    await expect(section.getByRole("button",{name:"Accept link"})).toHaveCount(0);
    await press("Undo review");
    await expect(section).toContainText("0 reviewed stories");
    expect(query("SELECT count(*) FROM media_link_decision")).toBe("2");
    expect(ledger()).toBe(before);
    expect(site.mock.writes).toEqual([]);
    expect((await Promise.all(responses)).join("")).not.toMatch(/never-expose|private-directory|machine1|mapped\/shows|test-token/);
  });
});

test.describe("durable notifications",()=>{
  test.use({localMedia:true});
  test("authenticates and bounds Sonarr imports, upgrades and root requests",async({page,site})=>{
    const uri=site.host+"/webhooks/";
    const query=(sql:string)=>execFileSync("sqlite3",[site.db,sql],{encoding:"utf8"}).trim();
    const send=async (route:string,key:string,data:object)=>{
      const response=await page.request.post(uri+route,{headers:{Authorization:"Bearer "+key},data});
      expect(await response.text()).not.toMatch(/never-expose|imported|private-directory|mock-import|mock-rescan/);
      return response.status();
    };
    const event={eventType:"Download",instanceName:"fixture"};
    const file={id:7,path:"/imported/never-expose.mkv",sourcePath:"/ignored/x.mkv"};
    const batch={...event,episodeFiles:[file]};
    const imported={...event,episodeFile:file,isUpgrade:true};
    expect((await page.request.post(uri+"sonarr",{data:imported})).status()).toBe(401);
    expect(await send("sonarr",webhookToken,imported)).toBe(401);
    expect(await send("sonarr",sonarrToken,{eventType:"Test"})).toBe(200);
    expect(await send("sonarr",sonarrToken,{eventType:"Grab"})).toBe(204);
    expect(await send("sonarr",sonarrToken,{...event,instanceName:"other",episodeFile:file})).toBe(422);
    expect(await send("sonarr",sonarrToken,{...event,episodeFiles:[file,{id:8,path:"/imported/../else.mkv"}]})).toBe(422);
    expect(await send("sonarr",sonarrToken,{...event,episodeFiles:Array(257).fill(file)})).toBe(413);
    expect(await send("sonarr",sonarrToken,{...event,extra:"a".repeat(524288)})).toBe(413);
    expect(await send("rescan",sonarrToken,{root:"anime",requestId:"x"})).toBe(401);
    expect(await send("rescan",rescanToken,{root:"anime",requestId:"x",path:"outside"})).toBe(400);
    expect(await send("rescan",rescanToken,{root:"anime",requestId:"x".repeat(1024)})).toBe(413);
    expect(query("SELECT count(*) FROM media_delivery")).toBe("0");
    for(const body of [batch,imported,batch])expect(await send("sonarr",sonarrToken,body)).toBe(202);
    expect(query("SELECT count(*) FROM media_delivery")).toBe("1");
    await expect.poll(()=>query("SELECT count(*) FROM scan_run WHERE outcome='complete'"),{timeout:9000}).toBe("1");
    expect(query("SELECT count(*) FROM media_target_run")).toBe("1");
    expect(query("SELECT count(*) FROM media_location")).toBe("2");
    await page.setViewportSize({width:320,height:740});
    await page.goto(site.host+"/settings",{waitUntil:"networkidle"});
    await expect(page.getByText("Sonarr",{exact:true})).toBeVisible();
    await page.locator("summary").filter({hasText:"Sonarr"}).press("Enter");
    await expect(page.getByText("/webhooks/sonarr",{exact:true})).toBeVisible();
    await expect(page.getByText(/Last folder check/)).toBeVisible();
    expect(await page.evaluate(()=>document.documentElement.scrollWidth)).toBeLessThanOrEqual(320);
    expect(await page.content()).not.toMatch(/never-expose|private-directory|mock-import-key|mock-rescan-key/);
    for(let i=0;i<2;i++)expect(await send("rescan",rescanToken,{root:"anime",requestId:"x"})).toBe(202);
    await expect.poll(()=>query("SELECT count(*) FROM media_root WHERE last_success IS NOT NULL"),{timeout:9000}).toBe("1");
    expect(query("SELECT count(*) FROM media_delivery")).toBe("2");
    expect(query("SELECT count(*) FROM hash_job")).toBe("0");
    expect(site.mock.scans).toBe(0);
  });
});

test.describe("webhook contention",()=>{
  test.use({localMedia:true,auditMedia:true});
  test("slow Plex sync allows durable import delivery during network waits",async({page,site})=>{
    site.mock.holdEpisodes=true;
    await site.button("Sync Plex").click();
    await expect.poll(()=>Boolean(site.mock.releaseEpisodes)).toBe(true);
    const url=site.host+"/webhooks/sonarr";
    const options={headers:{Authorization:"Bearer "+sonarrToken},data:{eventType:"Download",instanceName:"fixture",episodeFile:{id:43,path:"/imported/"+auditFile}}};
    try {
      expect((await page.request.post(url,{...options,timeout:4000})).status()).toBe(202);
      expect(execFileSync("sqlite3",[site.db,"SELECT count(*) FROM media_delivery"],{encoding:"utf8"}).trim()).toBe("1");
      await expect.poll(()=>execFileSync("sqlite3",[site.db,"SELECT count(*) FROM scan_run WHERE outcome='complete'"],{encoding:"utf8"}).trim(),{timeout:8000}).toBe("1");
    } finally {site.mock.releaseEpisodes!();}
    await expect(page.getByRole("status")).toContainText("Synced 2 series");
    expect((await page.request.post(url,options)).status()).toBe(202);
    expect(site.mock.writes).toEqual([]);
  });
});

test.describe("unlisted media",()=>{
  test.use({localMedia:true,auditMedia:true,unlistedMedia:true});
  test("reviews unlisted videos before hashing and keeps decisions private",async({page,site})=>{
    const query=(sql:string)=>execFileSync("sqlite3",["-cmd",".timeout 5000",site.db,sql],{encoding:"utf8"}).trim();
    const responses:Promise<string>[]=[];
    page.on("response",r=>{if(r.url().includes("/api/"))responses.push(r.text().catch(()=>""));});
    site.mock.auditParts=true;
    await page.goto(site.host+"/settings",{waitUntil:"networkidle"});
    const section=page.locator("section").filter({hasText:"Local media"});
    const press=(name:string)=>section.getByRole("button",{name,exact:true}).press("Enter");
    await press("Scan now");
    await expect(section).toContainText("11 videos");
    query("UPDATE file_observation SET observed_at=observed_at-120");
    await press("Scan now");
    await expect.poll(()=>query("SELECT count(*) FROM media_location WHERE presence='present' AND kind='video'")).toBe("11");
    await press("Open file audit");
    await press("Compare with Plex");
    await expect(section.getByRole("button",{name:"Review unlisted"})).toBeVisible();
    await expect(section).toContainText("1 Plex reference matched by path and size");
    await expect(section).toContainText("1 distinct path · 1 awaiting content verification");
    // The other show still has one reference outside the mapped root.
    await expect(section).toContainText("1 unmatched");
    await expect(section).not.toContainText("Plex reports 0 of");
    const scans=site.mock.scans;
    await press("Review unlisted");
    const panel=page.getByRole("region",{name:"Unlisted media"});
    await expect(panel).toContainText("10 videos");
    await press("Next unlisted");
    await expect(panel).toContainText("Page 2");
    await panel.getByLabel("Filter unlisted").selectOption("special");
    await expect(panel).toContainText("Possible special");
    await expect(panel).toContainText("OVA");
    await page.setViewportSize({width:320,height:740});
    await expect.poll(()=>page.evaluate(()=>document.documentElement.scrollWidth)).toBeLessThanOrEqual(320);
    await panel.getByRole("combobox",{name:"Category"}).selectOption("extra",{timeout:4000});
    await press("Save category");
    await expect(panel).toContainText("1 reviewed");
    await page.reload({waitUntil:"networkidle"});
    await press("Open file audit");
    await press("Review unlisted");
    await panel.getByLabel("Filter unlisted").selectOption("reviewed");
    await expect(panel).toContainText("Reviewed as extra");
    await press("Clear review");
    await expect(panel).toContainText("0 reviewed");
    expect(site.mock.scans).toBe(scans);
    expect(site.mock.writes).toEqual([]);
    expect(query("SELECT count(*) FROM unlisted_review")).toBe("2");
    for(const table of ["media_probe","hash_job","media_content","media_link_decision","story_episode"]){
      expect(query("SELECT count(*) FROM "+table)).toBe("0");
    }
    expect((await Promise.all(responses)).join("")).not.toMatch(/hidden-name|never-expose|private-directory|mapped\/shows|test-token/);
  });
});

test("editorial previews never silently change exports and label edits are reversible", async ({page,site})=>{
  site.mock.episodeIds=true;
  site.mock.supplementalId=10398389;
  await site.sync();
  execFileSync("sqlite3",[site.db,`
    INSERT INTO classification_scope(id,snapshot_id,family,slug,edition_year,ordering,checked_date,first_number,last_number,sources,digest)
    SELECT 'scope',h.snapshot_id,'fillerlists','example',2024,'Japanese broadcast','2026-11-30',1,12,'[]','sample'
    FROM provider_head h JOIN source_entry e ON h.entry_id=e.id WHERE e.external_key='12';
    INSERT INTO classification_head SELECT snapshot_id,family,id,'complete',1 FROM classification_scope;
    INSERT INTO classification_evidence
    SELECT 'scope',s.id,i.decision_id,d.story_episode_id,5,'900','canon',1
    FROM source_episode s JOIN current_identity i ON i.source_episode_id=s.id
    JOIN decision_part d ON d.decision_id=i.decision_id JOIN source_entry e ON e.id=s.entry_id
    WHERE s.source_key='105' AND e.external_key='12';
  `]);
  await page.reload();
  await site.nav("Library").click();
  const preview=page.locator(".label-index").filter({hasText:"Explicit additions"});
  await preview.getByText("Explicit additions · 1").click();
  await preview.getByRole("link",{name:/Chained Soldier/}).click();
  await expect(page.locator(".episode-row")).toHaveCount(1);
  await expect(page.locator(".episode-row")).toContainText("Unknown");
  await expect(site.button("Create Plex collection")).toBeDisabled();
  await page.setViewportSize({width:375,height:760});
  await page.locator(".episode-row").press("Enter");
  await expect(page.locator(".label-editor")).toContainText("Explicit proposal");
  await expect(page.getByRole("link",{name:/CC BY-SA/}).first()).toHaveAttribute("href","https://creativecommons.org/licenses/by-sa/4.0/");
  expect(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth)).toBe(true);
  await page.getByLabel("Episode classification").selectOption("Mixed");
  await site.button("Save label").click();
  await expect(site.button("Create Plex collection")).toBeEnabled();
  await page.locator(".episode-row").filter({hasText:"S02 E01"}).click();
  await site.button("Undo label").click();
  await expect(site.button("Create Plex collection")).toBeDisabled();
  expect(site.mock.writes).toHaveLength(0);
});

test("reviewer selects explicit additions and can withdraw individual approvals",async({page,site})=>{
  site.mock.episodeIds=true;
  site.mock.supplementalId=10398389;
  await site.sync();
  execFileSync("sqlite3",[site.db,`
    INSERT INTO classification_scope(id,snapshot_id,family,slug,edition_year,ordering,checked_date,first_number,last_number,sources,digest)
    SELECT 'scope',h.snapshot_id,'fillerlists','example',2024,'Japanese broadcast','2026-11-30',1,12,'[]','sample'
    FROM provider_head h JOIN source_entry e ON h.entry_id=e.id WHERE e.external_key='12';
    INSERT INTO classification_head SELECT snapshot_id,family,id,'complete',1 FROM classification_scope;
    INSERT INTO classification_evidence
    SELECT 'scope',s.id,i.decision_id,d.story_episode_id,CAST(s.source_key AS INTEGER)-100,s.source_key,
    CASE s.source_key WHEN '105' THEN 'canon' ELSE 'mixed' END,1
    FROM source_episode s JOIN current_identity i ON i.source_episode_id=s.id
    JOIN decision_part d ON d.decision_id=i.decision_id JOIN source_entry e ON e.id=s.entry_id
    WHERE s.source_key IN ('104','105') AND e.external_key='12';
  `]);
  await page.setViewportSize({width:375,height:760});
  await page.emulateMedia({reducedMotion:"reduce"});
  await page.reload();
  await site.nav("Library").click();
  const center=page.getByRole("region",{name:"Review center"});
  await center.getByText("Explicit additions · 2").press("Enter");
  await center.getByRole("link",{name:/Chained Soldier/}).first().click();
  const batch=page.getByRole("group",{name:"Approve explicit additions"});
  await expect(batch.getByRole("button")).toBeDisabled();
  await batch.getByRole("checkbox").first().press("Space");
  await expect(batch.getByRole("checkbox").first()).toBeFocused();
  await batch.getByRole("checkbox").last().check();
  expect(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth)).toBe(true);
  await batch.getByRole("button",{name:"Accept selected (2)"}).click();
  await expect(site.button("Accepted evidence")).toBeVisible();
  await site.button("Accepted evidence").click();
  await expect(page.locator(".episode-row")).toHaveCount(2);
  await page.locator(".episode-row").first().press("Enter");
  await site.button("Undo approval").click();
  await expect(page.locator(".episode-row")).toHaveCount(1);
  await page.locator(".episode-row").first().press("Enter");
  await site.button("Accept Canon").click();
  await expect(site.button("Explicit additions")).toHaveCount(0);
  expect(site.mock.writes).toEqual([]);
  expect(execFileSync("sqlite3",[site.db,"SELECT count(*) FROM classification_decision"]).toString().trim()).toBe("4");
});

test("alternate orders explain both positions and stay out of bulk approval and exports",async({page,site})=>{
  site.mock.episodeIds=true;
  site.mock.supplementalId=10398389;
  await site.sync();
  execFileSync("sqlite3",[site.db,`
    INSERT INTO classification_scope(id,snapshot_id,family,slug,edition_year,ordering,checked_date,first_number,last_number,sources,digest)
    SELECT 'scope',h.snapshot_id,'fillerlists','example',2024,'Japanese broadcast','2026-11-30',1,12,'[]','sample'
    FROM provider_head h JOIN source_entry e ON h.entry_id=e.id WHERE e.external_key='12';
    INSERT INTO classification_head SELECT snapshot_id,family,id,'complete',unixepoch() FROM classification_scope;
    INSERT INTO classification_evidence
    SELECT 'scope',s.id,i.decision_id,d.story_episode_id,CAST(s.source_key AS INTEGER)-95,s.source_key,'mixed',0
    FROM source_episode s JOIN current_identity i ON i.source_episode_id=s.id
    JOIN decision_part d ON d.decision_id=i.decision_id JOIN source_entry e ON e.id=s.entry_id
    WHERE s.source_key IN ('101','102','103') AND e.external_key='12';
    INSERT INTO classification_order_link
    SELECT 'scope',b.source_episode_id,a.source_episode_id,c.source_episode_id,2024,7,'10','20','stale'
    FROM classification_evidence a,classification_evidence b,classification_evidence c
    WHERE a.absolute=6 AND b.absolute=7 AND c.absolute=8;
  `]);
  await page.setViewportSize({width:375,height:760});
  await page.emulateMedia({reducedMotion:"reduce"});
  await page.reload();
  await site.nav("Library").click();
  const center=page.getByRole("region",{name:"Review center"});
  await center.getByText("Alternate orders · 1").press("Enter");
  await center.getByRole("link",{name:/Chained Soldier/}).first().click();
  await expect(page.locator(".episode-row")).toHaveCount(1);
  await page.locator(".episode-row").press("Enter");
  const editor=page.locator(".label-editor");
  await expect(editor).toContainText("Plex S01 E02 · TVmaze S2024 E07");
  await expect(editor).toContainText("Japanese broadcast #7");
  await expect(editor).toContainText("FillerLists uses TVmaze");
  await expect(editor).toContainText("Would add to future collections");
  await expect(site.button("Accept Mixed")).toBeVisible();
  await expect(page.getByRole("group",{name:"Approve explicit additions"})).toHaveCount(0);
  await expect(site.button("Create Plex collection")).toBeDisabled();
  expect(await page.evaluate(()=>document.documentElement.scrollWidth<=window.innerWidth)).toBe(true);
  await site.button("Accept Mixed").press("Enter");
  await expect(page.getByText(/This episode or label changed/).first()).toBeVisible();
  expect(site.mock.writes).toHaveLength(0);
  expect(execFileSync("sqlite3",[site.db,"SELECT count(*) FROM classification_decision"]).toString().trim()).toBe("0");
});
