import { defineConfig } from "tsup";
import pkg from "./package.json";

export default defineConfig({
  entry: ["src/index.ts"],
  format: ["cjs"],
  dts: true,
  clean: true,
  sourcemap: true,
  splitting: false,
  treeshake: true,
  minify: false,
  define: { __CLI_VERSION__: JSON.stringify(pkg.version) },
  banner: {
    js: "#!/usr/bin/env node",
  },
});
