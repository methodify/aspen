// What the console's page may load and run. The console shows what agents
// and other people's machines send, so the first line matters most: script
// runs only from the console's own files, never from inside the page.
//
// It's in the page itself, so a node, a controller, and GitHub Pages all
// serve it with the build. `frame-ancestors` works only as a header, and
// whoever serves the console sends it.
//
// It doesn't stop the page from sending data out: the console connects to
// whichever machines and relays you choose, and documents show pictures
// from the web.
const RULES: Record<string, string> = {
  "default-src": "'none'",
  "script-src": "'self'",
  // Elements carry computed sizes and colors in `style`.
  "style-src": "'self' 'unsafe-inline' https://fonts.googleapis.com",
  "font-src": "'self' https://fonts.gstatic.com",
  "img-src": "'self' data: blob: http: https:",
  "media-src": "'self' blob: http: https:",
  // A PDF: from a blob through a relay, else from its machine.
  "frame-src": "'self' blob: http: https:",
  "connect-src": "'self' http: https: ws: wss:",
  "worker-src": "'self'",
  "manifest-src": "'self'",
  "base-uri": "'none'",
  "form-action": "'none'",
};

export const POLICY = Object.entries(RULES)
  .map(([k, v]) => `${k} ${v}`)
  .join("; ");
