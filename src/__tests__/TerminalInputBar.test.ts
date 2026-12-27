import { flushPromises, mount } from "@vue/test-utils";
import { describe, expect, it, vi } from "vitest";

import TerminalInputBar from "../terminal/TerminalInputBar.vue";
import { i18n, t } from "../i18n";
import { DEFAULT_INPUT_BAR_HEIGHT, type QuickButton } from "../settings";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../dialogs/promptDialog", () => ({ promptText: vi.fn(async () => "") }));
vi.mock("../ai/ai", () => ({ aiComplete: vi.fn(async () => "") }));
const dialogs = vi.hoisted(() => ({ confirmDialog: vi.fn(async () => true) }));
vi.mock("../dialogs/nativeDialogs", () => dialogs);

function button(id: string, group: string | undefined, toolbar = "Default"): QuickButton {
  return { id, label: id, command: id, toolbar, group, hosts: [], sessionGroups: [], sendMode: "line" };
}

function mountBar(quickButtons: QuickButton[], extra: { height?: number } = {}) {
  return mount(TerminalInputBar, {
    props: { quickButtons, inputHistory: [], ...extra },
    global: { plugins: [i18n] },
  });
}

describe("TerminalInputBar height", () => {
  function textareaHeight(wrapper: ReturnType<typeof mountBar>) {
    return wrapper.find<HTMLTextAreaElement>(".terminal-input-textarea").element.style.height;
  }

  it("opens three rows tall by default", () => {
    expect(textareaHeight(mountBar([]))).toBe(`${DEFAULT_INPUT_BAR_HEIGHT}px`);
  });

  it("opens at the remembered height, and stays collapsed when it was collapsed", () => {
    expect(textareaHeight(mountBar([], { height: 120 }))).toBe("120px");
    expect(mountBar([], { height: 0 }).find(".terminal-input-textarea").exists()).toBe(false);
  });

  it("reports the height after a drag, but not after a click that did not move", async () => {
    const wrapper = mountBar([], { height: 100 });
    const handle = wrapper.find(".terminal-input-resize-handle");

    await handle.trigger("mousedown", { clientY: 300 });
    document.dispatchEvent(new MouseEvent("mouseup"));
    expect(wrapper.emitted("heightChange")).toBeUndefined();

    await handle.trigger("mousedown", { clientY: 300 });
    document.dispatchEvent(new MouseEvent("mousemove", { clientY: 250 }));
    document.dispatchEvent(new MouseEvent("mouseup"));
    expect(wrapper.emitted("heightChange")).toEqual([[150]]);
  });

  it("reports collapsing and re-expanding by double-click", async () => {
    const wrapper = mountBar([], { height: 100 });
    const handle = wrapper.find(".terminal-input-resize-handle");

    await handle.trigger("dblclick");
    await handle.trigger("dblclick");
    expect(wrapper.emitted("heightChange")).toEqual([[0], [DEFAULT_INPUT_BAR_HEIGHT]]);
  });
});

function visibleLabels(wrapper: ReturnType<typeof mountBar>) {
  return wrapper.findAll(".quick-btn").map((node) => node.text());
}

/** Open the library the way the user does: right-click the bar, then Manage. */
async function openLibrary(wrapper: ReturnType<typeof mountBar>) {
  await wrapper.find(".quick-buttons-bar").trigger("contextmenu");
  await wrapper.find(".quick-bar-menu-item--manage").trigger("click");
}

describe("TerminalInputBar groups", () => {
  it("hides the group picker while the toolbar holds a single group", () => {
    const wrapper = mountBar([button("a", "General"), button("b", undefined)]);
    expect(wrapper.find(".quick-group-select").exists()).toBe(false);
    expect(visibleLabels(wrapper)).toEqual(["a", "b"]);
  });

  it("narrows the bar to the picked group and offers every group of the toolbar", async () => {
    const wrapper = mountBar([button("a", "Docker"), button("b", "Git"), button("c", "Docker")]);
    const picker = wrapper.find<HTMLSelectElement>(".quick-group-select");
    expect(picker.findAll("option").map((option) => option.text())).toEqual([
      t("inputBar.allGroups"),
      "Docker",
      "Git",
    ]);

    await picker.setValue("Git");
    expect(visibleLabels(wrapper)).toEqual(["b"]);
    // One group on screen: its name would only repeat what the picker says.
    expect(wrapper.find(".quick-button-group-label").exists()).toBe(false);

    await picker.setValue("");
    expect(visibleLabels(wrapper)).toEqual(["a", "b", "c"]);
    expect(wrapper.findAll(".quick-button-group-label").map((node) => node.text())).toEqual(["Docker", "Git", "Docker"]);
  });

  it("falls back to all groups when the picked group leaves the toolbar", async () => {
    const wrapper = mountBar([button("a", "Docker"), button("b", "Git")]);
    await wrapper.find(".quick-group-select").setValue("Git");
    expect(visibleLabels(wrapper)).toEqual(["b"]);

    await wrapper.setProps({ quickButtons: [button("a", "Docker"), button("c", "Kube")] });
    expect(visibleLabels(wrapper)).toEqual(["a", "c"]);
  });

  it("offers the existing groups in the editor and lets a new one be typed", async () => {
    const wrapper = mountBar([button("a", "Docker"), button("b", "Git")]);
    await openLibrary(wrapper);

    const groupSelect = wrapper.find<HTMLSelectElement>(".quick-btn-editor-fields-grid select");
    expect(groupSelect.findAll("option").map((option) => option.text())).toEqual([
      "Docker",
      "Git",
      t("connect.groupNew"),
    ]);
    expect(groupSelect.element.value).toBe("Docker");

    await groupSelect.setValue("Git");
    await groupSelect.setValue("__auraterm_new_group__");
    const input = wrapper.find<HTMLInputElement>(".quick-btn-editor-input--group-name");
    await input.setValue("Kube");

    await wrapper.find(".quick-btn-editor-save").trigger("click");
    const saved = wrapper.emitted("buttonsChange")?.[0]?.[0] as QuickButton[];
    expect(saved.find((item) => item.id === "a")?.group).toBe("Kube");
    expect(saved.find((item) => item.id === "b")?.group).toBe("Git");
  });

  function sidebarLabels(wrapper: ReturnType<typeof mountBar>) {
    return wrapper.findAll(".quick-btn-editor-sidebar-label").map((node) => node.text());
  }

  it("narrows the editor's list to one group and keeps the detail pane on a listed button", async () => {
    const wrapper = mountBar([button("a", "Docker"), button("b", "Git"), button("c", "Docker", "Ops")]);
    await openLibrary(wrapper);
    expect(sidebarLabels(wrapper)).toEqual(["a", "b", "c"]);

    const groupFilter = wrapper.find<HTMLSelectElement>(".quick-btn-editor-filter--group");
    expect(groupFilter.findAll("option").map((option) => option.text())).toEqual([t("inputBar.allGroups"), "Docker", "Git"]);
    await groupFilter.setValue("Git");
    expect(sidebarLabels(wrapper)).toEqual(["b"]);
    expect(wrapper.find(".quick-btn-editor-sidebar-item.active").text()).toContain("b");

    // Narrowing to a toolbar drops groups it does not hold and resets the group pick.
    await wrapper.find(".quick-btn-editor-filter--toolbar").setValue("Ops");
    expect(groupFilter.findAll("option").map((option) => option.text())).toEqual([t("inputBar.allGroups"), "Docker"]);
    expect(sidebarLabels(wrapper)).toEqual(["c"]);
  });

  it("reorders within the filtered list without disturbing the buttons in between", async () => {
    const wrapper = mountBar([button("a", "Docker"), button("b", "Git"), button("c", "Docker")]);
    await openLibrary(wrapper);
    await wrapper.find(".quick-btn-editor-filter--group").setValue("Docker");
    expect(sidebarLabels(wrapper)).toEqual(["a", "c"]);

    const moveUp = wrapper.findAll(".quick-btn-editor-sidebar-actions button")[3];
    await moveUp.trigger("click");
    expect(sidebarLabels(wrapper)).toEqual(["c", "a"]);

    await wrapper.find(".quick-btn-editor-save").trigger("click");
    const saved = wrapper.emitted("buttonsChange")?.[0]?.[0] as QuickButton[];
    expect(saved.map((item) => item.id)).toEqual(["c", "b", "a"]);
  });

  it("adds a new button into the group and toolbar the list is narrowed to", async () => {
    const wrapper = mountBar([button("a", "Docker"), button("b", "Git", "Ops")]);
    await openLibrary(wrapper);
    await wrapper.find(".quick-btn-editor-filter--toolbar").setValue("Ops");
    await wrapper.find(".quick-btn-editor-filter--group").setValue("Git");

    await wrapper.find(".quick-btn-editor-add").trigger("click");
    expect(wrapper.findAll(".quick-btn-editor-sidebar-item")).toHaveLength(2);
    await wrapper.find(".quick-btn-editor-input--label").setValue("new");

    await wrapper.find(".quick-btn-editor-save").trigger("click");
    const saved = wrapper.emitted("buttonsChange")?.[0]?.[0] as QuickButton[];
    expect(saved[saved.length - 1]).toMatchObject({ label: "new", toolbar: "Ops", group: "Git" });
  });
});

describe("TerminalInputBar context menu", () => {
  it("has no edit button on the bar", () => {
    const wrapper = mountBar([button("a", "Docker")]);
    expect(visibleLabels(wrapper)).toEqual(["a"]);
  });

  it("offers only add and manage on the bar, and edit and delete on a button", async () => {
    const wrapper = mountBar([button("a", "Docker")]);
    await wrapper.find(".quick-buttons-bar").trigger("contextmenu");
    expect(wrapper.find(".quick-bar-menu-item--edit").exists()).toBe(false);
    expect(wrapper.find(".quick-bar-menu-item--add").exists()).toBe(true);

    await wrapper.find(".quick-btn").trigger("contextmenu");
    expect(wrapper.find(".quick-bar-menu-item--edit").exists()).toBe(true);
    expect(wrapper.find(".quick-bar-menu-item--delete").exists()).toBe(true);
  });

  it("does not send the command when a button is right-clicked", async () => {
    const wrapper = mountBar([button("a", "Docker")]);
    await wrapper.find(".quick-btn").trigger("contextmenu");
    expect(wrapper.emitted("send")).toBeUndefined();
  });

  it("opens the library on the button that was right-clicked", async () => {
    const wrapper = mountBar([button("a", "Docker"), button("b", "Git")]);
    await wrapper.findAll(".quick-btn")[1].trigger("contextmenu");
    await wrapper.find(".quick-bar-menu-item--edit").trigger("click");

    expect(wrapper.find(".quick-bar-menu").exists()).toBe(false);
    expect(wrapper.find<HTMLInputElement>(".quick-btn-editor-input--label").element.value).toBe("b");
  });

  it("adds a new button beside the one right-clicked", async () => {
    const wrapper = mountBar([button("a", "Docker"), button("b", "Git", "Ops")]);
    await wrapper.find(".quick-toolbar-select").setValue("Ops");
    await wrapper.find(".quick-btn").trigger("contextmenu");
    await wrapper.find(".quick-bar-menu-item--add").trigger("click");

    await wrapper.find(".quick-btn-editor-input--label").setValue("new");
    await wrapper.find(".quick-btn-editor-save").trigger("click");
    const saved = wrapper.emitted("buttonsChange")?.[0]?.[0] as QuickButton[];
    expect(saved[saved.length - 1]).toMatchObject({ label: "new", toolbar: "Ops", group: "Git" });
  });

  it("opens a new button from the empty-bar hint", async () => {
    const wrapper = mountBar([]);
    await wrapper.find(".quick-buttons-hint").trigger("click");
    expect(wrapper.findAll(".quick-btn-editor-sidebar-item")).toHaveLength(1);
  });

  it("deletes a button after confirmation, and keeps it when declined", async () => {
    const wrapper = mountBar([button("a", "Docker"), button("b", "Git")]);
    dialogs.confirmDialog.mockResolvedValueOnce(false);
    await wrapper.find(".quick-btn").trigger("contextmenu");
    await wrapper.find(".quick-bar-menu-item--delete").trigger("click");
    await flushPromises();
    expect(wrapper.emitted("buttonsChange")).toBeUndefined();

    await wrapper.find(".quick-btn").trigger("contextmenu");
    await wrapper.find(".quick-bar-menu-item--delete").trigger("click");
    await flushPromises();
    const saved = wrapper.emitted("buttonsChange")?.[0]?.[0] as QuickButton[];
    expect(saved.map((item) => item.id)).toEqual(["b"]);
  });

  it("closes on Escape", async () => {
    const wrapper = mountBar([button("a", "Docker")]);
    await wrapper.find(".quick-buttons-bar").trigger("contextmenu");
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await flushPromises();
    expect(wrapper.find(".quick-bar-menu").exists()).toBe(false);
  });
});

describe("TerminalInputBar IME composition", () => {
  function mountWithHistory() {
    return mount(TerminalInputBar, {
      props: { quickButtons: [], inputHistory: ["older command"] },
      global: { plugins: [i18n] },
    });
  }

  it.each([
    ["ArrowUp", {}],
    ["ArrowDown", {}],
    ["PageUp", {}],
    ["PageDown", {}],
    ["Enter", { ctrlKey: true }],
  ])("leaves %s to the input method while composing", async (key, modifiers) => {
    const wrapper = mountWithHistory();
    const textarea = wrapper.find<HTMLTextAreaElement>(".terminal-input-textarea");
    await textarea.setValue("ni");
    // Chinese IMEs use these keys to pick and page through candidates.
    const event = new KeyboardEvent("keydown", { key, isComposing: true, cancelable: true, ...modifiers });
    textarea.element.dispatchEvent(event);
    await flushPromises();

    expect(event.defaultPrevented).toBe(false);
    expect(textarea.element.value).toBe("ni");
    expect(wrapper.emitted("send")).toBeUndefined();
  });

  it("treats WebKit's composition keyCode 229 as composing", async () => {
    const wrapper = mountWithHistory();
    const textarea = wrapper.find<HTMLTextAreaElement>(".terminal-input-textarea");
    const event = new KeyboardEvent("keydown", { key: "PageUp", keyCode: 229, cancelable: true });
    textarea.element.dispatchEvent(event);
    await flushPromises();
    expect(event.defaultPrevented).toBe(false);
    expect(textarea.element.value).toBe("");
  });

  it("still navigates history when not composing", async () => {
    const wrapper = mountWithHistory();
    const textarea = wrapper.find<HTMLTextAreaElement>(".terminal-input-textarea");
    await textarea.trigger("keydown", { key: "PageUp" });
    expect(textarea.element.value).toBe("older command");
  });
});
