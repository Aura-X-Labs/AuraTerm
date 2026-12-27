import { flushPromises, mount } from "@vue/test-utils";
import { beforeEach, describe, expect, it, vi } from "vitest";

import MasterPasswordDialog from "../dialogs/MasterPasswordDialog.vue";
import { i18n, setLanguage, t } from "../i18n";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

function mountDialog(rememberAvailable = false) {
  return mount(MasterPasswordDialog, {
    props: { isOpen: true, rememberAvailable },
    global: { plugins: [i18n] },
  });
}

describe("MasterPasswordDialog", () => {
  beforeEach(() => {
    setLanguage("en");
    invoke.mockReset();
  });

  it("only requests verification, with device storage opt-in when available", async () => {
    let finish!: (ok: boolean) => void;
    invoke.mockReturnValueOnce(new Promise<boolean>((resolve) => { finish = resolve; }));
    const wrapper = mountDialog(true);
    const password = wrapper.get<HTMLInputElement>("#unlockPassword");
    const remember = wrapper.get<HTMLInputElement>("input[type=checkbox]");
    const unlock = wrapper.get<HTMLButtonElement>(".btn-primary");

    expect(remember.element.checked).toBe(false);
    await password.setValue("1234567");
    expect(unlock.element.disabled).toBe(true);
    await password.setValue("12345678");
    expect(unlock.element.disabled).toBe(false);
    await remember.setValue(true);
    await unlock.trigger("click");

    expect(invoke.mock.calls).toEqual([["verify_master_password", { password: "12345678", remember: true }]]);
    expect(wrapper.find(".loading-overlay").exists()).toBe(true);
    expect(wrapper.emitted("unlocked")).toBeUndefined();

    finish(true);
    await flushPromises();
    expect(wrapper.find(".loading-overlay").exists()).toBe(false);
    expect(wrapper.emitted("unlocked")).toHaveLength(1);
    expect(password.element.value).toBe("");
    expect(remember.element.checked).toBe(false);
  });

  it("allows retries after empty input, incorrect passwords and verification errors", async () => {
    const wrapper = mountDialog();
    const password = wrapper.get("#unlockPassword");
    expect(wrapper.find("input[type=checkbox]").exists()).toBe(false);
    await password.trigger("keyup.enter");
    expect(invoke).not.toHaveBeenCalled();
    expect(wrapper.get(".error-msg").text()).toBe(t("masterPassword.enterMasterPassword"));

    invoke.mockResolvedValueOnce(false).mockRejectedValueOnce("offline").mockResolvedValueOnce(true);
    await password.setValue("test-password");
    await password.trigger("keyup.enter");
    await flushPromises();
    expect(invoke).toHaveBeenCalledWith("verify_master_password", { password: "test-password", remember: false });
    expect(wrapper.get(".error-msg").text()).toBe(t("masterPassword.wrongPassword"));
    await password.trigger("keyup.enter");
    await flushPromises();
    expect(wrapper.get(".error-msg").text()).toBe(t("masterPassword.verifyFailed", { error: "offline" }));
    expect(wrapper.find(".loading-overlay").exists()).toBe(false);
    expect(wrapper.emitted("unlocked")).toBeUndefined();

    await password.trigger("keyup.enter");
    await flushPromises();
    expect(wrapper.emitted("unlocked")).toHaveLength(1);
    expect(wrapper.find(".error-msg").exists()).toBe(false);
  });

  it.each([".btn-secondary", ".close-btn", ".dialog-overlay"])("cancels via %s and clears the form", async (selector) => {
    const wrapper = mountDialog(true);
    const password = wrapper.get<HTMLInputElement>("#unlockPassword");
    const remember = wrapper.get<HTMLInputElement>("input[type=checkbox]");
    await password.setValue("test-password");
    await remember.setValue(true);
    await wrapper.get(selector).trigger("click");
    expect(wrapper.emitted("cancel")).toHaveLength(1);
    expect(invoke).not.toHaveBeenCalled();
    expect(password.element.value).toBe("");
    expect(remember.element.checked).toBe(false);
  });
});
