import { createRequire } from "node:module";

const require = createRequire(new URL("./oss-jsx-deps/package.json", import.meta.url));

export function interactions(name, edge) {
  const { createElement: h } = require("react");
  const { create } = require("react-test-renderer");
  if (name === "@tanstack/react-table") {
    return {
      inputs: ["sort"],
      draw(api) {
        const changes = [];
        function Table() {
          const table = api.useReactTable({
            data: [], columns: [], getCoreRowModel: api.getCoreRowModel(),
            onStateChange: () => changes.push("state"),
          });
          return h("button", { onClick: () => table.setSorting([{ id: "x", desc: true }]) },
            JSON.stringify(table.getState().sorting));
        }
        const view = create(h(Table));
        try {
          const button = () => view.root.findByType("button");
          button().props.onClick();
          return [changes, button().children[0]];
        } finally {
          view.unmount();
        }
      },
    };
  }

  if (edge) {
    return {
      inputs: ["warnings", "last-jump", "no-range"],
      draw(api, input) {
        const events = [];
        const props = {
          pageCount: 11, initialPage: 7, pageRangeDisplayed: 4, marginPagesDisplayed: 0,
          onPageChange: ({ selected }) => events.push(selected),
        };
        if (input === "warnings") Object.assign(props, {
          pageCount: 3, initialPage: 4, forcePage: 5, extraAriaContext: "pages",
          ariaLabelBuilder: n => String(n),
        });
        if (input === "no-range") props.pageRangeDisplayed = 0;
        const warn = console.warn;
        console.warn = message => events.push(message);
        let view;
        try {
          view = create(h(api.default, props));
          if (input === "warnings") {
            view.update(h(api.default, { ...props, pageCount: 3.5, forcePage: 6 }));
            view.unmount();
            view = create(h(api.default, { ...props, pageCount: 3.5 }));
          }
          const links = view.root.findAllByType("a");
          events.push(links.map(a => a.props["aria-label"]));
          if (input === "last-jump") {
            const event = { returnValue: true };
            const jump = links.find(a => a.props["aria-label"] === "Jump forward");
            if (!jump?.props.onClick) return [...events, "missing jump"];
            jump.props.onClick(event);
            events.push(event.returnValue);
          }
          return events;
        } finally {
          console.warn = warn;
          view?.unmount();
        }
      },
    };
  }
  return {
    inputs: ["navigate", "jump", "controlled", "empty", "gap", "cancel", "redirect"],
    draw(api, input) {
      const events = [];
      const props = {
        pageCount: 11, initialPage: 5, pageRangeDisplayed: 3, marginPagesDisplayed: 1,
        ariaLabelBuilder: (page, selected) => String(page) + (selected ? "*" : ""),
        onPageChange: ({ selected }) => events.push(["change", selected]),
        onPageActive: ({ selected }) => events.push(["active", selected]),
        onClick: info => {
          const { index, selected, nextSelectedPage, event, isPrevious, isNext, isBreak, isActive } = info;
          events.push(["click", index ?? null, selected, nextSelectedPage ?? null, event.type, isPrevious, isNext, isBreak, isActive]);
          if (input === "cancel") return false;
          if (input === "redirect") return 0;
        },
      };
      if (input === "controlled") {
        delete props.initialPage;
        props.forcePage = 1;
      }
      if (input === "gap") Object.assign(props, { pageCount: 6, initialPage: 3, pageRangeDisplayed: 1 });
      if (input === "empty") Object.assign(props, { pageCount: 0, initialPage: undefined,
        renderOnZeroPageCount: p => h("span", null, "count:" + p.pageCount) });
      const view = create(h(api.default, props));
      try {
        if (input === "empty") return view.toJSON()?.children;
        const links = () => view.root.findAllByType("a");
        const snapshot = () => events.push(["links", ...links().map(link => link.props["aria-label"])]);
        function click(label) {
          const target = links().find(link => link.props["aria-label"] === label);
          if (!target?.props.onClick) return events.push(["missing", label]);
          target.props.onClick({ type: "click", preventDefault: () => events.push(["prevent"]) });
          snapshot();
        }
        snapshot();
        if (input === "controlled") {
          view.update(h(api.default, { ...props, forcePage: 3 }));
          snapshot();
        } else if (input === "jump") {
          click("Jump forward");
          click("Jump backward");
        } else if (input === "navigate") {
          click("6*");
          click("Next page");
          click("Previous page");
          click("1");
          click("Previous page");
          click("11");
          click("Next page");
        } else if (input !== "gap") click("Next page");
        return events;
      } finally {
        view.unmount();
      }
    },
  };
}
