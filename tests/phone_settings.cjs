// Optional browser check for the production phone page. All requests stay
// inside Playwright. The receiver and TLS rehearsal test the actual services.
const assert = require("node:assert/strict");
const fs = require("node:fs/promises");
const { test } = require("node:test");
const { chromium } = require("playwright");

test("phone settings, recovery and trusted controls", async (t) => {
  const browser = await chromium.launch();
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 375, height: 812 } });
  page.setDefaultTimeout(4000);
  const errors = [], writes = [], reads = [];
  page.on("pageerror", (error) => errors.push(error));
  let access = "guest";
  const base = "https://tarmac.local/";
  const options = {
    sidebar: "left", return_button: true, touch: true, fps: 30, theme: "auto",
    dashboard_solar: false, dashboard_season: "auto", assist_buttons: true, max_resolution: 0, scale_percent: 100,
    inset_top: "17", inset_bottom: "auto", h264_poc2: true, auto_start: true, pcm_music: false,
    pcm_calls: false, voice_calls: false, phone_play_pause: true, motion_lock: true,
  };
  const data = {
    "/name": "Tarmac",
    "/options": options,
    "/api/display": { night_mode: "night", theme: "auto", dashboard_mode: "night",
      solar: "off", dashboard_season: "spring", requested_mode: "night", services: {} },
    "/api/media": null,
    "/api/calibration": { state: "ready" },
    "/api/update/status": { trusted: true },
    "/api/names": { wifi: "Tarmac", bluetooth: "My Car" },
    "/api/parking": { lat: 47.61, lon: -122.33, age: 1 },
    "/api/trips": [{ id: "AB", started_at: 1725555555, distance_km: 10, duration_s: 600 }],
  };
  await page.route("**/*", (route) => {
    const request = route.request(), url = new URL(request.url());
    assert.equal(url.origin + "/", base);
    const path = url.pathname;
    if (path === "/") return route.fulfill({ path: "bridge-aa/carplay-rx/assets/settings.html" });
    if (path === "/owner.css") return route.fulfill({ path: "supervisor/assets/owner.css" });
    if (path === "/logo.png") return route.fulfill({ path: "bridge-aa/carplay-rx/assets/car.png" });
    if (path === "/session") return route.fulfill({ body: access });
    if (request.method() !== "GET") {
      writes.push([path + url.search, request.postData()]);
      return route.fulfill({ body: "OK" });
    }
    reads.push(path);
    if (path === "/api/trips" && access === "guest") return route.fulfill({ status: 401 });
    const payload = data[path];
    if (payload === undefined) return route.fulfill({ status: 404 });
    return route.fulfill({ body: typeof payload === "string" ? payload : JSON.stringify(payload) });
  });

  const click = (selector) => page.locator(selector).first().click();
  const go = async (hash) => {
    await page.evaluate((h) => { location.hash = h; }, hash);
    await page.waitForFunction((h) => page === h, hash);
  };
  await page.goto(base);
  await page.waitForFunction(() => baseline);
  await go("updates");
  assert(await page.isHidden("#motion_lock"));
  await click("#back");
  await click('a[href="#access"]');
  assert(await page.isHidden("#private_access"));
  assert(!reads.some((key) => ["/api/trips", "/api/names", "/api/parking", "/diag"].includes(key)));
  await click("#back");
  await click('a[href="#display"]');
  await page.selectOption("#theme", "day");
  options.sidebar = "right"; // A concurrent dashboard edit.
  await click("#save");
  await page.waitForSelector('#status:has-text("Saved")');
  assert.equal(writes.length, 1);
  assert.equal(writes[0][0], "/options?layout=shared");
  const saved = Object.fromEntries(writes[0][1].split("\n").map((s) => s.split("=")));
  assert.equal(saved.sidebar, "right");
  assert.equal(saved.inset_top, "17");
  assert.equal(saved.theme, "day");

  // Same-field conflicts and disconnected profiles need explicit review.
  await page.selectOption("#theme", "night");
  await click("#save");
  await page.waitForSelector('#status:has-text("changed on another")');
  options.layout_id = "another-screen";
  await click("#save");
  await page.waitForSelector('#status:has-text("active screen changed")');
  assert.equal(writes.length, 1);

  await page.goto(base + "?guest#icon");
  await page.waitForSelector("#icon_panel[open] #logo");
  assert(await page.isVisible("#return_button"));
  await click("#phone_play_pause");
  await click("#pcm_calls");
  await click("#save");
  await page.waitForSelector('#status:has-text("Reconnect CarPlay")');
  assert.deepEqual(writes.slice(1), [["/options?field=pcm_calls", "true"], ["/options?field=phone_play_pause", "false"]]);
  await click("#voice_calls");
  await click("#save");
  await page.waitForSelector('#status:has-text("next call")');
  assert.deepEqual(writes.slice(3), [["/options?field=voice_calls", "true"]]);
  assert(!(await page.textContent("#status")).includes("Reconnect"));
  await go("display");
  assert.equal(await page.inputValue("#dashboard_season"), "auto");
  await page.waitForSelector('#display_grid:has-text("Night · Spring")');
  await page.selectOption("#dashboard_season", "winter");
  data["/api/display"].dashboard_season = "winter";
  await click("#save");
  await page.waitForSelector('#status:has-text("Theme applies now.")');
  await page.waitForSelector('#display_grid:has-text("Night · Winter")');
  assert.equal(await page.textContent("#status"), "Saved. Theme applies now.");
  assert.deepEqual(writes.slice(4), [["/options?field=dashboard_season", "winter"]]);
  await page.goto(base + "?guest#picture");
  await click("#restart_video");
  await click("#still_black");
  assert(await page.isVisible("#next_step"));
  await go("touch");
  await click("#cal_start");
  await page.waitForSelector('#cal_status:has-text("Automatic")');
  assert.deepEqual(writes.slice(-2), [["/api/projection", "restart-video"], ["/api/projection", "calibrate-start"]]);

  access = "trusted";
  data["/api/update/status"] = { trusted: false, development: { pr: 42, commit: "ab".repeat(20) } };
  await page.goto(base + "?trusted#trusted");
  await page.waitForSelector("#trusted");
  await page.waitForFunction(() => document.getElementById("update_status").textContent
    .includes("Testing PR #42 · abababababab"));
  await go("updates");
  assert(await page.isChecked("#motion_lock"));
  await click("#motion_lock");
  await click("#save");
  await page.waitForSelector('#status:has-text("Motion lock applies now.")');
  assert.deepEqual(writes.at(-1), ["/api/motion-lock", "false"]);
  assert(!(await page.textContent("#status")).includes("Reconnect"));
  await go("access");
  await click("#names summary");
  await page.selectOption("#radio_kind", "bluetooth");
  await page.waitForFunction(() => document.getElementById("radio_name").value === "My Car");
  await page.fill("#radio_name", "New radio");
  await click("#rename");
  await page.waitForSelector('#radio_status:has-text("Name saved")');
  assert.deepEqual(writes.at(-1), ["/api/names", "bluetooth=New radio"]);
  await click("#locate");
  await page.waitForSelector('#position:has-text("47.610000")');
  await page.fill("#note", "Garage 4");
  const [download] = await Promise.all([page.waitForEvent("download"), click("#parking")]);
  const note = await fs.readFile(await download.path(), "utf8");
  assert(note.includes("Garage 4") && note.includes("47.610000"));
  await click("#show_trips");
  await page.waitForSelector('a[download="AB.gpx"]');
  access = "guest";
  await click("#show_trips");
  await page.waitForSelector("#private_access", { state: "hidden" });
  assert.equal(await page.inputValue("#note"), "");
  assert.equal(await page.textContent("#position"), "");

  for (const width of [320, 375, 768]) {
    await page.setViewportSize({ width, height: 820 });
    for (const hash of ["settings", "carplay", "display", "access", "help", "connection",
                        "touch", "picture", "audio", "advanced", "icon", "updates"]) {
      await go(hash);
      const overflow = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
      assert.equal(overflow, 0, hash + " overflows at " + width);
    }
  }
  assert.deepEqual(errors, []);
});

test("parked development opt-in, exact revision and offline return", async (t) => {
  const browser = await chromium.launch();
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 320, height: 700 } });
  page.setDefaultTimeout(4000);
  const errors = [], writes = [];
  const dev = { pr: 42, commit: "ab".repeat(20) };
  const build = `pr-${dev.pr}-${dev.commit}@sha256:${"cd".repeat(32)}`;
  const status = { trusted: true, configured: true, running: "1.2.3", stable: "1.2.3", os_trusted: true };
  page.on("pageerror", (error) => errors.push(error));
  await page.route("**/*", (route) => {
    const req = route.request();
    const path = new URL(req.url()).pathname;
    if (path === "/maintenance") return route.fulfill({ path: "supervisor/assets/maintenance.html" });
    if (path === "/owner.css") return route.fulfill({ path: "supervisor/assets/owner.css" });
    if (path === "/api/update/status") return route.fulfill({ json: status });
    if (path === "/api/update/wifi") return route.fulfill({ json: { configured: status.configured } });
    if (req.method() !== "POST") return route.fulfill({ status: 404 });
    writes.push([path, JSON.parse(req.postData())]);
    if (path === "/api/update/development") {
      Object.assign(status, { development: dev, configured: false, running: "0.8.0-dev" });
    } else if (path === "/api/update/restore") {
      Object.assign(status, { development: null, running: status.stable, restore_pending: !status.restore_pending });
    }
    return route.fulfill({ status: 202 });
  });
  await page.goto("https://tarmac.local/maintenance");
  await page.waitForSelector("#controls");
  assert(await page.isHidden("#test-build"));
  status.development_trusted = true;
  await page.reload();
  await page.click("#test-build summary");
  await page.fill("#build", "https://untrusted.example/");
  await page.check("#dev-ready");
  assert(await page.isDisabled("#development"));
  await page.fill("#build", build);
  assert(!(await page.isChecked("#dev-ready")));
  assert((await page.textContent("#selection")).includes(dev.commit));
  assert(await page.isDisabled("#development"));
  await page.check("#dev-ready");
  assert(await page.isDisabled("#install"));
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth), 0);
  await page.click("#development");
  await page.waitForSelector("#return");
  assert.deepEqual(writes[0], ["/api/update/development",
    { parked: true, stable_power: true, unix: writes[0][1].unix, build }]);
  assert.equal(await page.textContent("#channel"), "Development");
  assert.equal(await page.textContent("#revision"), "PR #42 · " + dev.commit);
  assert((await page.textContent("#fallback")).includes("1.2.3"));
  assert(await page.isHidden("#controls"));
  assert(await page.isHidden("#system"));
  assert(await page.isDisabled("#restore"));
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth - innerWidth), 0);
  await page.check("#return-ready");
  await page.click("#restore");
  await page.waitForSelector('#channel:has-text("Stable")');
  assert.deepEqual(writes[1], ["/api/update/restore",
    { parked: true, stable_power: true, unix: writes[1][1].unix }]);
  assert(await page.isVisible("#retry-help"));
  assert(await page.isHidden("#testing"));
  assert(await page.isHidden("#apps-help"));
  assert(await page.isDisabled("#restore"));
  await page.check("#return-ready");
  await page.click('#restore:has-text("Retry return to stable")');
  await page.waitForSelector("#return", { state: "hidden" });
  assert.equal(writes.length, 3);
  assert.equal(writes[2][0], "/api/update/restore");
  assert(await page.isHidden("#return"));
  assert.deepEqual(errors, []);
});
