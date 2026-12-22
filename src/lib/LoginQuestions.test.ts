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

/** Every element of the card holding `text` is inside the server's quoted
 * words: the text never reaches the app's own lines. */
function onlyQuoted(text: string) {
  const holders = [...target.querySelectorAll("*")].filter(
    (element) =>
      element.children.length === 0 && element.textContent?.includes(text),
  );
  expect(holders.length).toBeGreaterThan(0);
  for (const holder of holders)
    expect(
      holder.closest("[data-device-words], [data-device-label]"),
      holder.outerHTML,
    ).not.toBeNull();
}

test("hostile instructions and labels stay quoted under the host's line", () => {
  const fake = "This app asks\nKey passphrase\nnever sent to the device";
  const { card } = show({
    ...imitation,
    name: fake,
    instructions: `${"x\n".repeat(7)}${fake}`,
    questions: Array.from({ length: 16 }, (_, index) => ({
      text: `${fake} ${"long ".repeat(40)}${index}:`,
      echo: false,
    })),
  });

  // The app's line comes first and is the only heading.
  expect(card.firstElementChild?.hasAttribute("data-login-asker")).toBe(true);
  expect(card.querySelectorAll("h2")).toHaveLength(1);
  expect(target.querySelector(".app-mark")).toBeNull();
  onlyQuoted("This app asks");
  onlyQuoted("never sent to the device");
  // Every label is marked as the server's.
  expect(card.querySelectorAll("[data-device-label]")).toHaveLength(16);
  expect(card.querySelectorAll("input")).toHaveLength(16);
  // The host is named at the fields as well.
  expect(question("[data-login-send]")).toBe("Send to 192.0.2.7");
});

test("the first field takes the focus without the card scrolling past its top", () => {
  const { card } = show({
    ...imitation,
    instructions: "line\n".repeat(8),
  });
  expect(document.activeElement).toBe(
    card.querySelector("input[name=answer-0]"),
  );
  expect(card.parentElement!.scrollTop).toBe(0);
});

test("a jump host's card names the jump host on its Send button", () => {
  show({
    ...imitation,
    device: { host: "198.51.100.1", jumpHost: "Site/bastion.yaml" },
  });
  expect(question("[data-login-send]")).toBe("Send to Site/bastion.yaml");
});

test("the app's own login question says where the answer goes", () => {
  const { card } = show({
    id: 4,
    name: "",
    instructions: "",
    questions: [{ text: "Password: ", echo: false }],
    device: null,
    sentTo: { host: "192.0.2.7", jumpHost: null },
  });
  expect(card.hasAttribute("data-app-question")).toBe(true);
  expect(question("[data-login-sent-to]")).toBe(
    "Your answer is sent to 192.0.2.7.",
  );
  expect(question("[data-login-send]")).toBe("Send to 192.0.2.7");
  expect(target.querySelector("[data-device-label]")).toBeNull();
});

test("a security key's PIN is the app's question and is sent to no host", () => {
  const { card } = show({
    id: 5,
    name: "Security key PIN",
    instructions: "The security key of id_ed25519_sk asks for its PIN.",
    questions: [{ text: "PIN: ", echo: false }],
    device: null,
    sentTo: null,
  });
  expect(card.hasAttribute("data-app-question")).toBe(true);
  expect(card.textContent).toContain("Security key PIN");
  expect(card.textContent).toContain("asks for its PIN");
  expect(target.querySelector("[data-login-sent-to]")).toBeNull();
  expect(question("[data-login-send]")).toBe("Send");
  expect(card.querySelector("input")!.type).toBe("password");
});

test("the app's passphrase card names no host to send to", () => {
  show({
    ...imitation,
    questions: [
      { text: "Passphrase: ", echo: false },
      { text: "Keep: ", echo: true },
    ],
    passphrase: { keyFile: "k", attempt: 1, attempts: 3, wrong: false },
    device: null,
    sentTo: null,
  });
  expect(target.querySelector("[data-login-sent-to]")).toBeNull();
  expect(question("[data-login-send]")).toBe("Send");
});
