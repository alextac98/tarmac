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
    dashboard_solar: false, assist_buttons: true, max_resolution: 0, scale_percent: 100,
    inset_top: "17", inset_bottom: "auto", h264_poc2: true, auto_start: true, pcm_music: false,
    pcm_calls: false, phone_play_pause: true,
  };
  const data = {
    "/name": "Tarmac",
    "/options": options,
    "/api/display": { night_mode: "night", theme: "auto", dashboard_mode: "night",
      solar: "off", requested_mode: "night", services: {} },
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
  await page.goto(base + "?guest#picture");
  await click("#restart_video");
  await click("#still_black");
  assert(await page.isVisible("#next_step"));
  await go("touch");
  await click("#cal_start");
  await page.waitForSelector('#cal_status:has-text("Automatic")');
  assert.deepEqual(writes.slice(-2), [["/api/projection", "restart-video"], ["/api/projection", "calibrate-start"]]);

  access = "trusted";
  await page.goto(base + "?trusted#trusted");
  await page.waitForSelector("#trusted");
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
