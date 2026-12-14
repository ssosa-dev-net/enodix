// Whose login question a card shows (#345): a server's words are quoted
// under a line the app writes, naming the host, and never become the
// card's title; only the app's own questions have its frame and mark.

import { flushSync, mount, unmount } from "svelte";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import LoginQuestions from "./LoginQuestions.svelte";
import type { LoginPrompt } from "./session";

let target: HTMLElement;
let shown: ReturnType<typeof mount> | null = null;

beforeEach(() => {
  target = document.createElement("div");
  document.body.append(target);
});

afterEach(() => {
  if (shown) unmount(shown);
  shown = null;
  target.remove();
});

function show(prompt: LoginPrompt) {
  const onanswer = vi.fn();
  shown = mount(LoginQuestions, {
    target,
    props: { prompt, ready: true, onanswer, oncancel: vi.fn() },
  });
  flushSync();
  return { onanswer, card: target.querySelector("[data-login-prompt]")! };
}

const question = (selector: string) =>
  target.querySelector(selector)?.textContent?.trim() ?? null;

/** A device after a refused login, wording its question as the app's
 * passphrase question. */
const imitation: LoginPrompt = {
  id: 3,
  name: "Key passphrase",
  instructions:
    "The private key C:\\Users\\me\\.ssh\\id_ed25519 is encrypted. Try 1 of 3; Cancel stops.",
  questions: [{ text: "Passphrase: ", echo: false }],
  device: { host: "192.0.2.7", jumpHost: null },
};

test("a device's question named Key passphrase is shown as the device's", () => {
  const { card } = show(imitation);

  expect(question("h2")).toBe("192.0.2.7 asks; your answer is sent to it.");
  expect(card.hasAttribute("data-device-question")).toBe(true);
  expect(card.hasAttribute("data-app-question")).toBe(false);
  expect(card.hasAttribute("data-passphrase-prompt")).toBe(false);
  expect(card.classList.contains("from-app")).toBe(false);
  // Its words are there, quoted below the app's line.
  const quoted = target.querySelector("[data-device-words]")!;
  expect(quoted.textContent).toContain("Key passphrase");
  expect(quoted.textContent).toContain("is encrypted. Try 1 of 3");
  expect(target.textContent).not.toContain("This app asks");
  // And no boxes to keep a passphrase: it is not the app's question.
  expect(target.querySelector("[data-passphrase-save]")).toBeNull();
});

test("its answer goes back as typed, to the device", () => {
  const { onanswer, card } = show(imitation);
  const input = card.querySelector<HTMLInputElement>("input[name=answer-0]")!;
  expect(input.type).toBe("password");
  input.value = "secret";
  input.dispatchEvent(new Event("input", { bubbles: true }));
  (card as HTMLFormElement).requestSubmit();
  expect(onanswer).toHaveBeenCalledWith(["secret"]);
});

test("a device's question that claims to be a passphrase one is still the device's", () => {
  // A prompt cannot be both: a server's never brings the app's boxes.
  show({
    ...imitation,
    passphrase: { keyFile: "k", attempt: 1, attempts: 3, wrong: false },
  });
  expect(target.querySelector("[data-passphrase-prompt]")).toBeNull();
  expect(target.querySelector("[data-app-question]")).toBeNull();
  expect(question("[data-login-asker]")).toBe(
    "192.0.2.7 asks; your answer is sent to it.",
  );
});

test("a jump host's question names the jump host", () => {
  show({
    ...imitation,
    name: "",
    instructions: "",
    device: { host: "198.51.100.1", jumpHost: "Site/bastion.yaml" },
  });
  expect(question("[data-login-asker]")).toBe(
    "The jump host Site/bastion.yaml (198.51.100.1) asks; your answer is sent to it.",
  );
  expect(target.querySelector("[data-device-words]")).toBeNull();
});

test("a question that does not say whose it is is shown as a server's", () => {
  const { card } = show({ ...imitation, device: undefined });
  expect(card.hasAttribute("data-app-question")).toBe(false);
  expect(question("[data-login-asker]")).toBe(
    "The server asks; your answer is sent to it.",
  );
});

test("the app's own passphrase question has the app's frame and mark", () => {
  const { card } = show({
    ...imitation,
    questions: [
      { text: "Passphrase: ", echo: false },
      { text: "Keep: ", echo: true },
    ],
    passphrase: { keyFile: "k", attempt: 1, attempts: 3, wrong: false },
    device: null,
  });
  expect(card.hasAttribute("data-app-question")).toBe(true);
  expect(card.hasAttribute("data-passphrase-prompt")).toBe(true);
  expect(card.classList.contains("from-app")).toBe(true);
  expect(question(".app-mark")).toBe("This app asks");
  expect(question("h2")).toBe("Key passphrase");
  expect(target.querySelector("[data-login-asker]")).toBeNull();
  expect(target.querySelector("[data-device-words]")).toBeNull();
});
