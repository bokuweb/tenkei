export type Comparison = "<" | "<=" | ">" | ">=" | "==" | "!=";
export type SiteCount = {
  evaluations: number;
  infections: number;
  original_true: number;
};

export type MutationBindings = {
  MutationSwitch: new (active?: string) => {
    choose(site: string, original: boolean, replacement: boolean): boolean;
    compareNumbers(site: string, operator: Comparison, left: number, right: number): boolean;
    count(site: string): string;
    free(): void;
  };
};

/** Measure the clean decision and execute the named mutation, when selected. */
export function createMutationSwitch(bindings: MutationBindings, active?: string) {
  const core = new bindings.MutationSwitch(active);
  return {
    choose(site: string, original: boolean, replacement: boolean): boolean {
      return core.choose(site, original, replacement);
    },
    compareNumbers(site: string, operator: Comparison, left: number, right: number): boolean {
      return core.compareNumbers(site, operator, left, right);
    },
    count(site: string): SiteCount | null {
      return JSON.parse(core.count(site));
    },
    free(): void {
      core.free();
    },
  };
}
