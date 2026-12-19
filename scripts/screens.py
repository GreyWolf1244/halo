"""Capture screenshots of the real Halo UI (ui/) running in headless Chromium
against the mocked backend (ui/js/mock.js). Usage:
    python3 scripts/screens.py [out_dir]
"""
import functools, http.server, os, sys, threading
from playwright.sync_api import sync_playwright

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', 'ui')
OUT = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else 'screens')
os.makedirs(OUT, exist_ok=True)

class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *a): pass
    def end_headers(self):
        self.send_header('Cache-Control', 'no-store')
        super().end_headers()

srv = http.server.ThreadingHTTPServer(('127.0.0.1', 0), functools.partial(Quiet, directory=ROOT))
threading.Thread(target=srv.serve_forever, daemon=True).start()
BASE = f'http://127.0.0.1:{srv.server_address[1]}'
errors = []

def page(b, w, h, scale=1.5):
    pg = b.new_page(viewport={'width': w, 'height': h}, device_scale_factor=scale)
    pg.on('pageerror', lambda e: errors.append(f'{pg.url}: {e}'))
    pg.on('console', lambda m: m.type == 'error' and errors.append(f'{pg.url}: {m.text}'))
    return pg

with sync_playwright() as p:
    b = p.chromium.launch()
    # Main window pages
    pg = page(b, 1280, 820)
    pg.goto(f'{BASE}/index.html?no-onboarding#home'); pg.wait_for_timeout(1800)
    pg.screenshot(path=f'{OUT}/window-home.png')
    for name in ['History', 'Stats', 'Speakers', 'Dictionary', 'Models', 'Settings']:
        pg.evaluate(f"window.__halo.go('{name}')"); pg.wait_for_timeout(1900)
        if name == 'History':
            pg.click('.hcard:has-text("Google Docs") >> nth=0'); pg.wait_for_timeout(300)
            pg.click('[data-view="diff"]'); pg.wait_for_timeout(500)
            pg.evaluate("document.querySelector('.page').scrollTop = 0"); pg.wait_for_timeout(300)
        pg.screenshot(path=f'{OUT}/window-{name.lower()}.png')
    # Light theme
    pg.evaluate("window.__halo.setSettings({theme:'light'})"); pg.evaluate("window.__halo.go('Home', {force:true})"); pg.wait_for_timeout(1800)
    pg.screenshot(path=f'{OUT}/window-home-light.png')
    pg.evaluate("window.__halo.setSettings({theme:'dark'})")
    # Speakers: enrollment in progress
    pg.evaluate("window.__halo.go('Speakers')"); pg.wait_for_timeout(1500)
    pg.fill('#ename', 'Kyle'); pg.click('#estart'); pg.wait_for_timeout(400)
    pg.click('[data-a="rec"]'); pg.wait_for_timeout(500); pg.click('[data-a="stop"]'); pg.wait_for_timeout(700)
    pg.click('[data-a="rec"]'); pg.wait_for_timeout(500); pg.click('[data-a="stop"]'); pg.wait_for_timeout(700)
    pg.click('[data-a="rec"]'); pg.wait_for_timeout(900)
    pg.screenshot(path=f'{OUT}/window-speakers-enrolling.png')
    pg.close()
    # Onboarding
    pg = page(b, 1280, 820)
    pg.goto(f'{BASE}/index.html#home')
    pg.evaluate("1")
    pg.wait_for_timeout(300)
    pg.evaluate("import('./js/pages/onboarding.js').then(m => m.start(window.__halo, () => {}))"); pg.wait_for_timeout(1500)
    pg.screenshot(path=f'{OUT}/onboarding-welcome.png')
    pg.fill('#oname', 'Daniel'); pg.click('#go'); pg.wait_for_timeout(1400)
    pg.screenshot(path=f'{OUT}/onboarding-mic.png')
    pg.close()

    # Pill states, docked bottom
    for st in ['idle', 'listening', 'speaking', 'polishing', 'inserted', 'search', 'docs', 'error']:
        pg = page(b, 900, 260, 2)
        pg.goto(f'{BASE}/overlay.html?demo={st}&wins=1'); pg.wait_for_timeout(1300)
        pg.screenshot(path=f'{OUT}/pill-{st}.png')
        pg.close()
    # Edge docking
    for edge in ['top', 'left', 'right']:
        pg = page(b, 1100, 700, 1.5)
        pg.goto(f'{BASE}/overlay.html?demo=speaking&edge={edge}&pos=0.45'); pg.wait_for_timeout(1400)
        pg.screenshot(path=f'{OUT}/pill-edge-{edge}.png')
        pg.close()
    # Edge transition: orb mid-drag with the target edge glowing
    pg = page(b, 1100, 700, 1.5)
    pg.goto(f'{BASE}/overlay.html?demo=listening'); pg.wait_for_timeout(1000)
    box = pg.eval_on_selector('#pill', 'e => { const r = e.getBoundingClientRect(); return [r.x + r.width/2, r.y + r.height/2] }')
    pg.mouse.move(box[0], box[1]); pg.mouse.down()
    for i in range(1, 16):
        pg.mouse.move(box[0] + i * 4, box[1] - i * 28); pg.wait_for_timeout(30)
    for i in range(1, 12):
        pg.mouse.move(box[0] + 60 + i * 32, box[1] - 420 + i * 4); pg.wait_for_timeout(30)
    pg.wait_for_timeout(350)
    pg.screenshot(path=f'{OUT}/pill-drag-orb.png')
    pg.mouse.move(1060, 300); pg.wait_for_timeout(250)
    pg.mouse.up(); pg.wait_for_timeout(330)
    pg.screenshot(path=f'{OUT}/pill-drag-stretch.png')
    pg.wait_for_timeout(1200)
    pg.screenshot(path=f'{OUT}/pill-drag-settled.png')
    pg.close()
    b.close()

srv.shutdown()
print('\n'.join(errors) if errors else 'no page errors')
print('saved to', OUT)
