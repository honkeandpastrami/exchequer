# Exchequer web app

```sh
npm ci
npm run dev      # http://localhost:5173, API proxied to 127.0.0.1:7438 (EXCHEQUER_API)
npm run gen      # regenerate src/lib/api/schema.d.ts from ../api/openapi.json
just web-check   # from the repo root: what CI runs
```

To sign in, run the API with `EXCHEQUER_ORIGIN=http://localhost:5173 just serve`, and invite
yourself, from `server/`:

```sh
EXCHEQUER_ORIGIN=http://localhost:5173 DB_HOST=$PWD/.pgdata DB_USER=exchequer \
    DB_NAME=exchequer cargo run -p server -- invite Alex
```

- Components take fonts, colors, sizes and spacing only from `src/lib/theme/tokens.css`.
- Use only relative paths: the app runs under any proxy prefix.
- Shape a page's data in `src/lib/views/`, with unit tests, not in components.
