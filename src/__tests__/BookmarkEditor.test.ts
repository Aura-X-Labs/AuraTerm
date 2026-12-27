import { flushPromises, mount, type DOMWrapper, type VueWrapper } from "@vue/test-utils";
import { beforeEach, describe, expect, it, vi } from "vitest";

import BookmarkEditor from "../bookmarks/BookmarkEditor.vue";
import { i18n, setLanguage } from "../i18n";
import type { SavedConnection } from "../types";

const tauri = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: tauri.invoke }));

const SAVED_KEY = "-----BEGIN OPENSSH PRIVATE KEY-----\nc2F2ZWQ\n-----END OPENSSH PRIVATE KEY-----\n";
const PICKED_KEY = "-----BEGIN OPENSSH PRIVATE KEY-----\ncGlja2Vk\n-----END OPENSSH PRIVATE KEY-----\n";
const GENERATED_KEY = {
  privateKey: "-----BEGIN OPENSSH PRIVATE KEY-----\nZ2VuZXJhdGVk\n-----END OPENSSH PRIVATE KEY-----\n",
  publicKey: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGenerated ops@10.0.0.5",
  fingerprint: "SHA256:generated",
};

function connection(overrides: Partial<SavedConnection> = {}): SavedConnection {
  return {
    id: "web-1",
    name: "web-1",
    protocol: "ssh",
    host: "10.0.0.5",
    port: 22,
    user: "ops",
    authType: "key",
    createdAt: 1,
    ...overrides,
  };
}

type Editor = VueWrapper<InstanceType<typeof BookmarkEditor>>;

function mountEditor(saved: SavedConnection): Editor {
  return mount(BookmarkEditor, {
    props: { connection: saved },
    global: { plugins: [i18n] },
  });
}

/** What the native file dialog answers with next. */
let pickedKeyFile: { name: string; content: string } | null = null;

/** Browse, then confirm the native file dialog on a file. */
async function pickKeyFile(
  scope: { get(selector: string): Omit<DOMWrapper<Element>, "exists"> },
  content: string,
  name: string,
) {
  pickedKeyFile = { name, content };
  await scope.get(".private-key-picker-btn").trigger("click");
  await flushPromises();
}

async function save(wrapper: Editor): Promise<SavedConnection> {
  await wrapper.get(".bookmark-editor-btn.primary").trigger("click");
  const saves = wrapper.emitted("save");
  expect(saves).toHaveLength(1);
  return saves![0][0] as SavedConnection;
}

beforeEach(() => {
  setLanguage("en");
  tauri.invoke.mockImplementation(async (command: string) => {
    if (command === "ssh_generate_key_pair") {
      return GENERATED_KEY;
    }
    if (command === "ssh_pick_private_key_file") {
      return pickedKeyFile;
    }
    throw new Error(`unexpected invoke: ${command}`);
  });
});

describe("BookmarkEditor private keys", () => {
  it("shows a saved key as saved, without revealing it or offering a box to paste into", async () => {
    const wrapper = mountEditor(connection({ privateKey: SAVED_KEY }));

    expect(wrapper.get(".private-key-display").text()).toBe("Saved private key");
    expect(wrapper.html()).not.toContain("c2F2ZWQ");
    // Only the post-connect commands box is left as a textarea.
    expect(wrapper.findAll("textarea")).toHaveLength(1);

    // Saving untouched keeps the key.
    expect((await save(wrapper)).privateKey).toBe(SAVED_KEY);
  });

  it("replaces the key with one picked from a local file", async () => {
    const wrapper = mountEditor(connection({ privateKey: SAVED_KEY }));
    await pickKeyFile(wrapper, PICKED_KEY, "id_ed25519");

    expect(wrapper.get(".private-key-display").text()).toBe("id_ed25519");
    expect((await save(wrapper)).privateKey).toBe(PICKED_KEY);
  });

  it("keeps the saved key when the picked file is not a private key", async () => {
    const wrapper = mountEditor(connection({ privateKey: SAVED_KEY }));
    await pickKeyFile(wrapper, "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIB ops@host", "id_ed25519.pub");

    expect(wrapper.get(".private-key-error").text()).toContain("That is a public key.");
    expect(wrapper.get(".private-key-display").text()).toBe("Saved private key");
    expect((await save(wrapper)).privateKey).toBe(SAVED_KEY);
  });

  it("clears the key", async () => {
    const wrapper = mountEditor(connection({ privateKey: SAVED_KEY }));
    const clear = wrapper.findAll(".private-key-picker-btn").find((button) => button.text() === "Clear");
    await clear!.trigger("click");

    expect(wrapper.get(".private-key-display").text()).toBe("No private key selected");
    expect((await save(wrapper)).privateKey).toBe("");
  });

  it("generates a key, and shows its public half only while that key is in the draft", async () => {
    const wrapper = mountEditor(connection());
    expect(wrapper.get(".private-key-display").text()).toBe("No private key selected");

    const generate = wrapper.findAll(".private-key-picker-btn").find((button) => button.text() === "Generate");
    await generate!.trigger("click");
    await flushPromises();
    expect(tauri.invoke).toHaveBeenCalledWith("ssh_generate_key_pair", { passphrase: null, comment: "ops@10.0.0.5" });
    expect(wrapper.get(".private-key-display").text()).toBe("Generated Ed25519 (SHA256:generated)");
    expect((wrapper.get(".generated-key-row textarea").element as HTMLTextAreaElement).value)
      .toBe(GENERATED_KEY.publicKey);

    await pickKeyFile(wrapper, PICKED_KEY, "id_ed25519");
    expect(wrapper.find(".generated-key-row").exists()).toBe(false);
    expect((await save(wrapper)).privateKey).toBe(PICKED_KEY);
  });

  it("shows a failed generation beside the picker, until the key changes", async () => {
    tauri.invoke.mockRejectedValueOnce("Failed to generate Ed25519 key: rng");
    const wrapper = mountEditor(connection());
    const generate = wrapper.findAll(".private-key-picker-btn").find((button) => button.text() === "Generate");
    await generate!.trigger("click");
    await flushPromises();
    expect(wrapper.get(".private-key-error").text()).toBe("Failed to generate Ed25519 key: rng");

    await pickKeyFile(wrapper, PICKED_KEY, "id_ed25519");
    expect(wrapper.find(".private-key-error").exists()).toBe(false);
  });

  it("takes a jump host's key from a local file too", async () => {
    const wrapper = mountEditor(connection({
      authType: "agent",
      jumpHosts: [{ id: "jump-1", host: "bastion", port: 22, user: "jump", authType: "key", privateKey: SAVED_KEY }],
    }));
    const card = wrapper.get(".bookmark-advanced-card");
    expect(card.find("textarea").exists()).toBe(false);
    expect(card.get(".private-key-display").text()).toBe("Saved private key");

    await pickKeyFile(card, PICKED_KEY, "bastion_key");
    expect(card.get(".private-key-display").text()).toBe("bastion_key");

    const saved = await save(wrapper);
    expect(saved.jumpHosts).toEqual([
      { id: "jump-1", host: "bastion", port: 22, user: "jump", authType: "key", privateKey: PICKED_KEY },
    ]);
    // The caller's bookmark is not edited in place.
    expect(wrapper.props("connection").jumpHosts![0].privateKey).toBe(SAVED_KEY);
  });
});

describe("BookmarkEditor secret fields", () => {
  function field(wrapper: Editor, selector: string) {
    return wrapper.get<HTMLInputElement>(`input${selector}`);
  }

  function toggleFor(wrapper: Editor, selector: string) {
    return field(wrapper, selector).element.closest(".secret-input")!.querySelector("button")!;
  }

  it("masks the saved password until asked, and masks it again on a second click", async () => {
    const wrapper = mountEditor(connection({ authType: "password", password: "hunter2" }));
    const password = field(wrapper, ".bookmark-password");
    expect(password.element.type).toBe("password");
    expect(password.element.value).toBe("hunter2");

    const toggle = toggleFor(wrapper, ".bookmark-password");
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
    expect(toggle.getAttribute("aria-label")).toBe("Show password");

    toggle.click();
    await flushPromises();
    expect(password.element.type).toBe("text");
    expect(toggle.getAttribute("aria-pressed")).toBe("true");
    expect(toggle.getAttribute("aria-label")).toBe("Hide password");

    toggle.click();
    await flushPromises();
    expect(password.element.type).toBe("password");
  });

  it("saves an edit made while the password is shown", async () => {
    const wrapper = mountEditor(connection({ authType: "password", password: "hunter2" }));
    toggleFor(wrapper, ".bookmark-password").click();
    await flushPromises();
    await field(wrapper, ".bookmark-password").setValue("correct horse");

    expect((await save(wrapper)).password).toBe("correct horse");
  });

  it("reveals each secret on its own: passphrase, jump host and auto-login response", async () => {
    const wrapper = mountEditor(connection({
      passphrase: "key-pass",
      jumpHosts: [{ id: "jump-1", host: "bastion", port: 22, user: "jump", authType: "password", password: "bastion-pw" }],
      autoLoginRules: [{ expect: "Password:", response: "sudo-pw" }],
    }));
    const selectors = [".bookmark-passphrase", ".jump-password", ".rule-response"];
    for (const selector of selectors) {
      expect(field(wrapper, selector).element.type).toBe("password");
    }

    toggleFor(wrapper, ".jump-password").click();
    await flushPromises();
    expect(field(wrapper, ".jump-password").element.type).toBe("text");
    expect(field(wrapper, ".jump-password").element.value).toBe("bastion-pw");
    expect(field(wrapper, ".bookmark-passphrase").element.type).toBe("password");
    expect(field(wrapper, ".rule-response").element.type).toBe("password");

    const saved = await save(wrapper);
    expect(saved.passphrase).toBe("key-pass");
    expect(saved.jumpHosts![0].password).toBe("bastion-pw");
    expect(saved.autoLoginRules![0].response).toBe("sudo-pw");
  });

  it("starts masked again when the editor is reopened", async () => {
    const saved = connection({ authType: "password", password: "hunter2" });
    const first = mountEditor(saved);
    toggleFor(first, ".bookmark-password").click();
    await flushPromises();
    expect(field(first, ".bookmark-password").element.type).toBe("text");
    first.unmount();

    const second = mountEditor(saved);
    expect(field(second, ".bookmark-password").element.type).toBe("password");
  });
});
