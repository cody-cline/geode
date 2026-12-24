/**
 * What the keys in `server.properties` mean.
 *
 * Presentation only. The file on disk stays the source of truth for which keys
 * exist — this table decorates the ones it recognises and says nothing about
 * the rest, so a key added by a future Minecraft version, a plugin or a fork
 * still appears and still saves. That is deliberate: a hard-coded list of
 * "supported" keys would start wrong the next time Mojang adds one.
 *
 * Nothing here adds a key that is not already in the file. Vanilla rewrites
 * the file on shutdown and drops what it does not recognise, so a key invented
 * by this UI would silently vanish.
 */

export type PropertyGroup =
  | "World"
  | "Players"
  | "Network"
  | "Performance"
  | "Security"
  | "Management API";

/** The order groups are shown in — most-reached-for first. */
export const GROUP_ORDER: PropertyGroup[] = [
  "World",
  "Players",
  "Network",
  "Performance",
  "Security",
  "Management API",
];

export type Control =
  | { kind: "bool" }
  | { kind: "int"; min?: number; max?: number; unit?: string }
  | { kind: "enum"; options: { value: string; label: string }[] }
  | { kind: "text"; placeholder?: string; secret?: boolean };

export interface PropertyInfo {
  group: PropertyGroup;
  label: string;
  description: string;
  control: Control;
  /**
   * Why editing this while the server runs is a bad idea. Shown as a warning
   * rather than a block — it is the user's server.
   */
  danger?: string;
  /**
   * A console command that applies the same change immediately. The file makes
   * it stick across restarts; the command makes it true now.
   */
  liveCommand?: (value: string) => string;
}

const bool = (): Control => ({ kind: "bool" });
const int = (min?: number, max?: number, unit?: string): Control => ({
  kind: "int",
  min,
  max,
  unit,
});
const text = (placeholder?: string, secret?: boolean): Control => ({
  kind: "text",
  placeholder,
  secret,
});
const enumOf = (...values: [string, string][]): Control => ({
  kind: "enum",
  options: values.map(([value, label]) => ({ value, label })),
});

export const PROPERTY_INFO: Record<string, PropertyInfo> = {
  // --- World ---------------------------------------------------------------
  "level-name": {
    group: "World",
    label: "World folder",
    description:
      "The folder the world is saved in. Geode also keeps this server's datapacks inside it.",
    control: text("world"),
    danger:
      "The running server keeps saving to the old folder, and datapacks would be written somewhere it is not reading. This is the most common way to appear to lose a world.",
  },
  "level-seed": {
    group: "World",
    label: "World seed",
    description:
      "Seed for generating a new world.",
    control: text("blank for random"),
  },
  "level-type": {
    group: "World",
    label: "World type",
    description: "Which terrain generator the world is made with.",
    control: enumOf(
      ["minecraft:normal", "Normal"],
      ["minecraft:flat", "Superflat"],
      ["minecraft:large_biomes", "Large biomes"],
      ["minecraft:amplified", "Amplified"],
      ["minecraft:single_biome_surface", "Single biome"],
    ),
  },
  "generator-settings": {
    group: "World",
    label: "Generator settings",
    description:
      "JSON describing custom terrain, mainly the layers of a superflat world.",
    control: text("{}"),
  },
  "generate-structures": {
    group: "World",
    label: "Generate structures",
    description:
      "Whether villages, temples and strongholds appear in new chunks.",
    control: bool(),
  },
  difficulty: {
    group: "World",
    label: "Difficulty",
    description:
      "How hard mobs hit, and whether hostile ones spawn at all.",
    control: enumOf(
      ["peaceful", "Peaceful"],
      ["easy", "Easy"],
      ["normal", "Normal"],
      ["hard", "Hard"],
    ),
    liveCommand: (value) => `difficulty ${value}`,
  },
  gamemode: {
    group: "World",
    label: "Default game mode",
    description: "The mode players start in when they first join.",
    control: enumOf(
      ["survival", "Survival"],
      ["creative", "Creative"],
      ["adventure", "Adventure"],
      ["spectator", "Spectator"],
    ),
    liveCommand: (value) => `defaultgamemode ${value}`,
  },
  "force-gamemode": {
    group: "World",
    label: "Force game mode",
    description:
      "Put players back into the default mode every time they join.",
    control: bool(),
  },
  hardcore: {
    group: "World",
    label: "Hardcore",
    description: "Death is permanent — players become spectators.",
    control: bool(),
    danger:
      "Turning this on changes what death means for everyone already playing on this world.",
  },
  "allow-nether": {
    group: "World",
    label: "Allow the Nether",
    description: "Whether nether portals work.",
    control: bool(),
  },
  pvp: {
    group: "World",
    label: "Player vs player",
    description: "Whether players can damage each other directly.",
    control: bool(),
  },
  "spawn-monsters": {
    group: "World",
    label: "Spawn monsters",
    description:
      "Hostile mob spawning. Redundant when the difficulty is peaceful.",
    control: bool(),
  },
  "spawn-animals": {
    group: "World",
    label: "Spawn animals",
    description:
      "Passive mob spawning. Does not remove animals already in the world.",
    control: bool(),
  },
  "spawn-npcs": {
    group: "World",
    label: "Spawn villagers",
    description: "Whether villagers spawn in generated villages.",
    control: bool(),
  },
  "initial-enabled-packs": {
    group: "World",
    label: "Data packs enabled at creation",
    description:
      "Built-in data packs switched on for the world, comma separated.",
    control: text("vanilla"),
  },
  "initial-disabled-packs": {
    group: "World",
    label: "Data packs disabled at creation",
    description:
      "Built-in data packs deliberately left off.",
    control: text(),
  },
  "max-world-size": {
    group: "World",
    label: "World border",
    description:
      "Radius in blocks past which the world stops generating.",
    control: int(1, 29999984, "blocks"),
    danger:
      "Shrinking the border strands any players and structures that are already outside it.",
  },

  // --- Players -------------------------------------------------------------
  "max-players": {
    group: "Players",
    label: "Player slots",
    description: "How many people can be connected at once.",
    control: int(0, 200),
  },
  motd: {
    group: "Players",
    label: "Server description",
    description:
      "The line shown under the server name in the multiplayer list.",
    control: text("A Minecraft Server"),
  },
  "allow-flight": {
    group: "Players",
    label: "Allow flight",
    description:
      "Permit flight from mods and elytra without the anti-cheat kicking players.",
    control: bool(),
  },
  "player-idle-timeout": {
    group: "Players",
    label: "Idle kick",
    description: "Kick a player after this long with no input. 0 never kicks.",
    control: int(0, undefined, "minutes"),
  },
  "white-list": {
    group: "Players",
    label: "Whitelist",
    description: "Only players on the whitelist may join.",
    control: bool(),
    liveCommand: (value) => `whitelist ${value === "true" ? "on" : "off"}`,
  },
  "enforce-whitelist": {
    group: "Players",
    label: "Enforce whitelist immediately",
    description:
      "Kick already-connected players who are not on the whitelist when it is reloaded.",
    control: bool(),
  },
  "hide-online-players": {
    group: "Players",
    label: "Hide the player list",
    description: "Leave player names out of the server-list ping.",
    control: bool(),
  },
  "resource-pack": {
    group: "Players",
    label: "Resource pack URL",
    description:
      "Pack offered to players when they join. Must be a direct download link.",
    control: text("https://…"),
  },
  "resource-pack-sha1": {
    group: "Players",
    label: "Resource pack checksum",
    description:
      "SHA-1 of the pack so clients can cache it. Strongly recommended whenever a URL is set.",
    control: text("40 hex characters"),
  },
  "resource-pack-prompt": {
    group: "Players",
    label: "Resource pack message",
    description: "Custom message on the accept or decline dialog.",
    control: text(),
  },
  "require-resource-pack": {
    group: "Players",
    label: "Require the resource pack",
    description: "Disconnect players who decline it.",
    control: bool(),
  },
  "resource-pack-id": {
    group: "Players",
    label: "Resource pack ID",
    description:
      "A UUID identifying the pack, so clients can keep the one they already have across reconnects instead of downloading it again.",
    control: text("00000000-0000-0000-0000-000000000000"),
  },
  "enable-code-of-conduct": {
    group: "Players",
    label: "Show a code of conduct",
    description:
      "Show joining players a code of conduct, read from a codeofconduct folder beside this file and matched to their language.",
    control: bool(),
    danger:
      "Switched on with no code-of-conduct file present, players may not get past the join screen.",
  },
  "bug-report-link": {
    group: "Players",
    label: "Bug report link",
    description:
      "Where the in-game report-a-bug link sends players. Blank hides the link altogether.",
    control: text("https://…"),
  },
  "broadcast-console-to-ops": {
    group: "Players",
    label: "Show console commands to ops",
    description: "Ops see commands run from the server console.",
    control: bool(),
  },
  "broadcast-rcon-to-ops": {
    group: "Players",
    label: "Show RCON commands to ops",
    description: "Ops see commands run over RCON.",
    control: bool(),
  },

  // --- Network -------------------------------------------------------------
  "server-ip": {
    group: "Network",
    label: "Bind address",
    description:
      "Which local network interface to listen on. Almost always left blank.",
    control: text("every interface"),
    danger: "Changes the address players connect to.",
  },
  "server-port": {
    group: "Network",
    label: "Port",
    description:
      "The port players connect to. Sharing a server does not open it: forward this one on your router yourself, or point a tunnel at it.",
    control: int(1, 65535),
    danger: "Changes the address players connect to.",
  },
  "online-mode": {
    group: "Network",
    label: "Verify accounts with Mojang",
    description:
      "Off means anyone can join under any username. Only correct behind a proxy on a closed network.",
    control: bool(),
    danger:
      "Turning this off lets anyone join as anyone, including as an operator, and stops Minecraft encrypting what players and the server send each other. It is the most consequential switch in this file.",
  },
  "enable-status": {
    group: "Network",
    label: "Answer server-list pings",
    description:
      "Off makes the server look offline in the multiplayer list while still accepting joins.",
    control: bool(),
  },
  "prevent-proxy-connections": {
    group: "Network",
    label: "Block proxied connections",
    description:
      "Reject players whose Mojang-reported region does not match their address.",
    control: bool(),
    danger: "Can lock out an existing proxy setup.",
  },
  "network-compression-threshold": {
    group: "Network",
    label: "Compression threshold",
    description:
      "Packets larger than this are compressed. -1 disables compression, 0 compresses everything.",
    control: int(-1, undefined, "bytes"),
    danger:
      "Disabling compression over the internet makes the server close to unusable.",
  },
  "rate-limit": {
    group: "Network",
    label: "Packet rate limit",
    description: "Kick players who exceed this many packets a second. 0 is unlimited.",
    control: int(0),
    danger: "A low value kicks legitimate players.",
  },
  "enable-query": {
    group: "Network",
    label: "Enable the query protocol",
    description: "Expose a status endpoint for external monitoring tools.",
    control: bool(),
  },
  "query.port": {
    group: "Network",
    label: "Query port",
    description: "Port that status endpoint listens on.",
    control: int(1, 65535),
  },
  "enable-rcon": {
    group: "Network",
    label: "Enable RCON",
    description: "Allow remote console access over the network.",
    control: bool(),
    danger:
      "RCON is not encrypted, so anyone on the way can read the password and take over the console. It refuses to start with a blank one.",
  },
  "rcon.port": {
    group: "Network",
    label: "RCON port",
    description: "Port RCON listens on.",
    control: int(1, 65535),
  },
  "rcon.password": {
    group: "Network",
    label: "RCON password",
    description:
      "Password for remote console. Stored in plain text in this file, beside the world.",
    control: text(undefined, true),
    danger: "Stored in plain text, and RCON will not start without one.",
  },
  "accepts-transfers": {
    group: "Network",
    label: "Accept transferred players",
    description:
      "Allow players sent here by another server rather than connecting to this address themselves.",
    control: bool(),
    danger:
      "Any server that knows your address can push players at you, so leave it off unless you control where they come from.",
  },
  "use-native-transport": {
    group: "Network",
    label: "Use native networking",
    description: "A Linux-only optimisation. Harmless elsewhere.",
    control: bool(),
  },

  // --- Performance ---------------------------------------------------------
  "view-distance": {
    group: "Performance",
    label: "View distance",
    description:
      "How far players can see. The single biggest lever on processor load and bandwidth.",
    control: int(2, 32, "chunks"),
  },
  "simulation-distance": {
    group: "Performance",
    label: "Simulation distance",
    description:
      "How far mobs, crops and redstone keep ticking. Should not exceed the view distance.",
    control: int(3, 32, "chunks"),
  },
  "entity-broadcast-range-percentage": {
    group: "Performance",
    label: "Entity visibility range",
    description: "Scales how far away entities are sent to clients.",
    control: int(10, 1000, "%"),
  },
  "max-tick-time": {
    group: "Performance",
    label: "Watchdog timeout",
    description:
      "Kill the server if one tick takes longer than this. -1 disables the watchdog.",
    control: int(-1, undefined, "ms"),
    danger:
      "Set too low, ordinary lag spikes become crashes. Set to -1, a hung tick hangs forever.",
  },
  "max-chained-neighbor-updates": {
    group: "Performance",
    label: "Redstone update limit",
    description:
      "Cap on chained block updates before the server gives up, so a redstone bomb cannot stall it.",
    control: int(),
  },
  "sync-chunk-writes": {
    group: "Performance",
    label: "Synchronous chunk writes",
    description:
      "Flush chunks to disk immediately. Safer if the machine loses power, slower on some disks.",
    control: bool(),
  },
  "region-file-compression": {
    group: "Performance",
    label: "Region compression",
    description: "Trade disk space against processor time when saving chunks.",
    control: enumOf(
      ["deflate", "Deflate (smaller)"],
      ["lz4", "LZ4 (faster)"],
      ["none", "None"],
    ),
  },
  "pause-when-empty-seconds": {
    group: "Performance",
    label: "Pause when empty after",
    description:
      "Stop ticking the world once nobody has been online this long. 0 never pauses.",
    control: int(0, undefined, "seconds"),
  },
  "enable-jmx-monitoring": {
    group: "Performance",
    label: "Expose JMX metrics",
    description: "Publish tick metrics for profilers to read.",
    control: bool(),
  },

  // --- Security ------------------------------------------------------------
  "enforce-secure-profile": {
    group: "Security",
    label: "Require signed chat",
    description:
      "Reject players without a Mojang-signed chat profile. Some chat-altering mods need this off.",
    control: bool(),
    danger: "Can lock out players whose clients do not sign chat.",
  },
  "op-permission-level": {
    group: "Security",
    label: "Operator level",
    description: "What operators are allowed to do.",
    control: enumOf(
      ["1", "1 — bypass spawn protection"],
      ["2", "2 — single-player commands"],
      ["3", "3 — player management"],
      ["4", "4 — everything, including stopping the server"],
    ),
  },
  "function-permission-level": {
    group: "Security",
    label: "Function permission level",
    description:
      "The permission level datapack functions and command blocks run at.",
    control: enumOf(
      ["1", "1 — bypass spawn protection"],
      ["2", "2 — single-player commands"],
      ["3", "3 — player management"],
      ["4", "4 — everything"],
    ),
  },
  "enable-command-block": {
    group: "Security",
    label: "Enable command blocks",
    description: "Whether command blocks run at all.",
    control: bool(),
  },
  "spawn-protection": {
    group: "Security",
    label: "Spawn protection radius",
    description:
      "Area around spawn that non-operators cannot build in. 0 turns it off.",
    control: int(0, undefined, "blocks"),
  },
  "log-ips": {
    group: "Security",
    label: "Log player addresses",
    description:
      "Write joining players' addresses to the log. Turn off to keep logs shareable.",
    control: bool(),
  },
  "chat-spam-threshold-seconds": {
    group: "Security",
    label: "Chat spam threshold",
    description:
      "How much chat a player may send in quick succession before being kicked for spamming. 0 turns the kick off.",
    control: int(0, 600, "seconds"),
    danger: "At 0 nothing stops a player flooding chat.",
  },
  "command-spam-threshold-seconds": {
    group: "Security",
    label: "Command spam threshold",
    description:
      "The same limit for commands rather than chat. 0 turns the kick off.",
    control: int(0, 600, "seconds"),
    danger: "At 0 a player can run commands fast enough to lag the server.",
  },
  "text-filtering-config": {
    group: "Security",
    label: "Chat filter configuration",
    description:
      "Configuration for a chat-filtering service. Used by Realms; blank on nearly every other server.",
    control: text(),
  },
  "text-filtering-version": {
    group: "Security",
    label: "Chat filter version",
    description: "Which version of that filter configuration format to read.",
    control: int(0, 1),
  },

  // --- Management API ------------------------------------------------------
  // A JSON-RPC API over a WebSocket, added as a better-designed replacement for
  // RCON: a bearer token instead of a password, and TLS on by default.
  "management-server-enabled": {
    group: "Management API",
    label: "Enable the management API",
    description:
      "Turn on the management protocol — a modern alternative to RCON for controlling the server programmatically.",
    control: bool(),
    danger:
      "With TLS left on and no keystore set, enabling this stops the whole server from starting.",
  },
  "management-server-host": {
    group: "Management API",
    label: "Bind address",
    description:
      "Which interface the management API listens on. Leave it on localhost unless it is behind a firewall.",
    control: text("localhost"),
    danger:
      "Anyone who can reach this address with the secret can control the server.",
  },
  "management-server-port": {
    group: "Management API",
    label: "Port",
    description:
      "Port the management API listens on. 0 takes a free one at startup, which means a different port after every restart — set a fixed one if a tool has to find it.",
    control: int(0, 65535),
  },
  "management-server-secret": {
    group: "Management API",
    label: "Access token",
    description:
      "A 40-character token clients must present. Left blank, the server generates one at startup and writes it back into this file.",
    control: text(undefined, true),
    danger:
      "Stored in plain text beside the world, and anyone holding it can control the server.",
  },
  "management-server-tls-enabled": {
    group: "Management API",
    label: "Encrypt with TLS",
    description:
      "Encrypt management connections. On by default, and it needs a keystore below.",
    control: bool(),
    danger:
      "Leaving this on without a keystore stops the server from starting at all.",
  },
  "management-server-tls-keystore": {
    group: "Management API",
    label: "TLS keystore",
    description: "Path to the PKCS#12 keystore holding the certificate to serve.",
    control: text(),
  },
  "management-server-tls-keystore-password": {
    group: "Management API",
    label: "Keystore password",
    description: "Password for that keystore file.",
    control: text(undefined, true),
    danger: "Stored in plain text in this file.",
  },
  "management-server-allowed-origins": {
    group: "Management API",
    label: "Allowed origins",
    description:
      "Comma-separated web origins allowed to connect. A request whose Origin header is not on this list is refused.",
    control: text(),
  },
  "status-heartbeat-interval": {
    group: "Management API",
    label: "Status heartbeat",
    description:
      "How often the management API pushes a status notification to connected clients. 0 turns it off.",
    control: int(0, undefined, "seconds"),
  },
};

/**
 * Keys that older files still carry and modern servers ignore. Recognised so
 * they can be labelled rather than left looking like something worth setting.
 */
export const RETIRED_KEYS: Record<string, string> = {
  "snooper-enabled": "No longer used — removed in 1.18.",
  "announce-player-achievements": "Replaced by the announceAdvancements game rule.",
  "max-build-height": "No longer used — removed in 1.17.",
  "resource-pack-hash": "Superseded by resource-pack-sha1.",
  "previews-chat": "Only existed in 1.19.1.",
};

/**
 * Settings newer Minecraft versions moved out of this file and turned into
 * game rules. They still work where they appear — an older server reads them
 * from here — but on a current server they are set with `/gamerule` instead,
 * which is worth saying to anyone who goes looking for one and cannot find it.
 */
export const NOW_A_GAMERULE = new Set([
  "pvp",
  "allow-nether",
  "spawn-monsters",
  "spawn-animals",
  "spawn-npcs",
  "enable-command-block",
]);

/**
 * Keys that are only read when the world is first created, so changing them on
 * an existing server does nothing to what is already generated.
 */
export const CREATION_ONLY = new Set([
  "level-seed",
  "level-type",
  "generator-settings",
  "generate-structures",
  "initial-enabled-packs",
  "initial-disabled-packs",
]);
