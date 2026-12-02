# Website and links from Google Calendar

The website is built from `site-src/` and `brand/` and published on the `gh-pages` branch.
The built `site/` folder is never committed to `main`.

```
python3 site-src/build.py     # writes site/
```

- `site-src/index.html` is the template, `site-src/en.json` and `de.json` hold the texts.
  English lives at `/`, German at `/de/`. Both files must have exactly the same keys, otherwise
  the build fails.
- `site-src/style.css` holds all styles. The pages' CSP allows no inline styles.
- `favicon.svg` is `brand/logo.svg`. The link preview `social.svg` is `brand/social-template.svg`
  with the logo inserted; `social.png` (what social networks need) is rendered from it with
  `rsvg-convert` when that is installed. No image is kept twice in the repository.
- The `/open/` redirect is bilingual and picks the language from the browser settings.

## Publishing

`.github/workflows/pages.yml` builds the site and pushes it to `gh-pages` whenever `site-src/`,
the logo or the preview template change on `main` (or by hand: *Actions → Pages → Run workflow*).
GitHub Pages serves that branch: *Settings → Pages → Deploy from a branch → `gh-pages`, root*.
The site is at `https://kaboome-org.github.io/kaboome/`, which is also the default base for links
in Kaboome. A fork sets its own with `kb --dir <folder> links https://…`.

The base belongs to the shared settings and must be the same on all devices, otherwise the devices
keep rewriting each other's entries.

## Links from Google Calendar

Google Calendar only makes `http(s)://` links clickable, not `kaboome://` links. Every "Blocked"
entry therefore starts with `https://<site>/open/#<ref>`. That page calls `kaboome://open/<ref>`,
which opens the app.

- The reference sits after the `#`. Browsers never send that part to the server.
- The page loads nothing from third parties. Its Content Security Policy allows only its own
  inline script (by hash) and the service worker.
- The script accepts only references of exactly 32 characters `0-9a-v` and ignores anything else.

## Offline

Every page registers a service worker (`site-src/sw.js`). It caches the start pages, `/open/`, the
stylesheet and the logo on the first visit. `/open/` is then served from the cache first and
refreshed in the background, so a link from Google Calendar opens Kaboome even without network.
Other pages come from the network first, with the cache as fallback. Activation deletes the caches
of other versions, including those of the old Kaboome demo that had a service worker at the same path.
After changing the list of cached files, raise the version in `CACHE`.

## Testing locally

```
python3 site-src/build.py
python3 -m http.server --bind 127.0.0.1 --directory site 8765
kb --dir <folder> links http://127.0.0.1:8765
kb --dir <folder> sync          # writes the new links into the "Blocked" entries
```

A click on the link in Google Calendar then opens the local page and Kaboome from there.
The built app (`npm run tauri build` in `apps/desktop`) must have been started once, only then does macOS know `kaboome://`.
