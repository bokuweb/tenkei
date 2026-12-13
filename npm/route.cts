import type * as upstream from "@tanstack/oracles/route" with { "resolution-mode": "import" };

const route: typeof upstream = require("@tanstack/oracles/route");
namespace route {
  export type OracleRoute = upstream.OracleRoute;
}
export = route;
