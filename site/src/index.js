const API_ORIGIN = "https://api.plainsets.com";

function shouldProxyToApi(pathname) {
  return (
    pathname === "/mcp" ||
    pathname.startsWith("/mcp/") ||
    pathname.startsWith("/oauth/") ||
    pathname.startsWith("/auth/") ||
    pathname.startsWith("/.well-known/")
  );
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (url.hostname === "www.plainsets.com") {
      url.hostname = "plainsets.com";
      return Response.redirect(url.toString(), 301);
    }

    if (shouldProxyToApi(url.pathname)) {
      const upstreamUrl = new URL(url.pathname + url.search, API_ORIGIN);
      const headers = new Headers(request.headers);
      headers.set("X-Forwarded-Host", url.hostname);
      headers.set("X-Forwarded-Proto", "https");
      headers.delete("Host");

      const init = {
        method: request.method,
        headers,
        redirect: "manual",
      };
      if (request.method !== "GET" && request.method !== "HEAD") {
        init.body = request.body;
      }

      return fetch(upstreamUrl.toString(), init);
    }

    return env.ASSETS.fetch(request);
  },
};
