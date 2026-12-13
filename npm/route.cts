import type * as api from "./route.js" with { "resolution-mode": "import" };

declare const route: typeof api;
declare namespace route {
  type OracleRoute = api.OracleRoute;
}
export = route;
