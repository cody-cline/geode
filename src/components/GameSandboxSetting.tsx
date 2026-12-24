import SandboxSetting from "./SandboxSetting";

import type { Instance } from "../lib/types";

/**
 * `SandboxSetting` for a game, with what a game's sandbox does not stop. A
 * server has no screen and no microphone, so none of this is true of one.
 */
export default function GameSandboxSetting({
  instance,
  allowed,
  onChange,
}: {
  instance: Instance;
  allowed: boolean;
  onChange: (allowed: boolean) => void;
}) {
  return (
    <SandboxSetting
      what="game"
      missing={instance.sandboxMissing}
      allowed={allowed}
      onChange={onChange}
    >
      <p className="hint">
        A bad mod could still use the internet, your microphone and your
        Minecraft session, and on many desktops see what you type in other
        programs. To let the game use one more folder, put a link to it in the
        game&rsquo;s folder.
      </p>
    </SandboxSetting>
  );
}
