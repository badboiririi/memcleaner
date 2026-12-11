export default {
    async fetch(request, env) {
        if (new URL(request.url).pathname !== "/api/install") {
            return new Response(null, { status: 404 });
        }
        if (request.method !== "POST") {
            return new Response(null, { status: 405, headers: { Allow: "POST" } });
        }
        if (request.headers.get("Content-Length") !== "32") {
            return new Response(null, { status: 400 });
        }
        const id = await request.text();
        if (id.length !== 32 || !/^[0-9a-f]{32}$/.test(id)) {
            return new Response(null, { status: 400 });
        }
        try {
            await env.INSTALLS.prepare("INSERT INTO installs (id) VALUES (?) ON CONFLICT(id) DO NOTHING").bind(id).run();
            return new Response(null, { status: 204 });
        } catch {
            return new Response(null, { status: 503 });
        }
    },
};
