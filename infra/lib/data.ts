import { Duration } from "aws-cdk-lib";
import {
  AttributeType,
  BillingMode,
  ProjectionType,
  StreamViewType,
  Table,
  TableEncryption,
} from "aws-cdk-lib/aws-dynamodb";
import { Key } from "aws-cdk-lib/aws-kms";
import { IMAGE_AT_ATTRIBUTE, IMAGE_INDEX } from "@mindfultech/shared";
import { Construct } from "constructs";
import { removalPolicyFor, type Stage } from "./stage";

export class Data extends Construct {
  readonly messages: Table;
  readonly connections: Table;
  readonly channels: Table;
  readonly users: Table;
  /** Task Manager (Phase 6): board rows + membership rows, see backend/src/handlers/tasks.ts. */
  readonly boards: Table;
  readonly tasks: Table;
  /** Web Push (Phase 8): one row per browser/device that enabled notifications. */
  readonly pushSubscriptions: Table;
  /** Company calendar (Phase 19): meetings, vacation requests and holidays, see backend/src/handlers/calendar.ts. */
  readonly events: Table;
  /** Vacation ledger: one row per person and year (allowance, used, pending). */
  readonly vacationBalances: Table;
  /**
   * AI Notes hub (Phase 29): one pointer per person to each AI notes card
   * (`userId` + the card's message `sk`, which orders by time), so "all my
   * notes, newest first" is one query; the cards stay in `messages`.
   */
  readonly meetingNotes: Table;
  /** Phase 40: a call's full notes (`raw`, `polished`, `qa#<userId>#<askedAt>`) by `callId`. */
  readonly noteDetails: Table;
  /**
   * Channel calls (Phase 36): one row per channel with a call going on (who
   * is in it, through which connection). Rows expire (`expiresAt`) as a
   * safety net; the call Lambda and `$disconnect` keep it current.
   */
  readonly callRooms: Table;
  /**
   * Pins and Files & Links (Phase 38): per conversation, one small row per
   * shared file, per link and per pinned message (`file#…`, `link#…`,
   * `pin#…`), written with the messages, so those lists read one page of
   * rows instead of scanning the history. See @mindfultech/shared media.ts.
   */
  readonly channelMedia: Table;
  /** Phase 60: per channel, its time entries and hourly rates. */
  readonly timeLog: Table;
  /**
   * Ventas (Phase 73): accounts, contacts, opportunities, meetings, calls,
   * documents, generated results and the change log, one partition per
   * organization (`pk`), a row per item (`sk`).
   */
  readonly sales: Table;
  /** Música (Phase 78): one row per room (its queue, its clock, who's listening). */
  readonly music: Table;
  /**
   * Message search (Phase 42): an inverted index. Per conversation, one tiny
   * row per term of each message (`<term>#<message sk>`), kept in step with
   * `messages` by its stream (`search-indexer`). See @mindfultech/shared search.ts.
   */
  readonly messageSearch: Table;
  /**
   * AI Insights (Phase 39): one row per day with the morning's analysis of the
   * AI news (`feed` + `day`, so the newest is one query). See
   * backend/src/lib/newsInsights.ts.
   */
  readonly newsInsights: Table;
  /** Phase 82: the social sources of AI News (Instagram accounts) and their posts. */
  readonly newsSocial: Table;
  /** Phase 83: the WhatsApp bridge's idempotency and sent-message rows. */
  readonly whatsapp: Table;
  /**
   * AI Skills (Phase 44): the catalog of Claude Code skills, `skillId` + `sk`
   * (`meta`, one `file#<path>` per companion file). See backend/src/lib/skills.ts.
   */
  readonly skills: Table;
  /**
   * The AI Tech Radar's table (Phase 56). The radar was removed in Phase 74:
   * nothing reads or writes it any more; the table stays so its data isn't lost.
   */
  readonly techRadar: Table;
  /**
   * Vault (Phase 45): the team's passwords, by `secretId`. Passwords are
   * encrypted with `vaultKey` before they're written (`encryptedPassword`).
   * Phase 46: lists Scan for the metadata only (the Lambda's policy allows no
   * other Scan) and filter by who each secret is shared with
   * (`allowedUserIds`). See backend/src/lib/vault.ts.
   */
  readonly vault: Table;
  /** The customer-managed KMS key the Vault's passwords are encrypted with (rotated yearly). */
  readonly vaultKey: Key;

  constructor(scope: Construct, id: string, props: { stage: Stage }) {
    super(scope, id);
    const common = {
      billingMode: BillingMode.PAY_PER_REQUEST,
      removalPolicy: removalPolicyFor(props.stage),
    };

    this.messages = new Table(this, "Messages", {
      ...common,
      tableName: `slack-${props.stage}-messages`,
      partitionKey: { name: "channelId", type: AttributeType.STRING },
      sortKey: { name: "sk", type: AttributeType.STRING },
      // Secret messages carry `expiresAt` (epoch seconds, 7 days out); nothing else does.
      timeToLiveAttribute: "expiresAt",
      // Phase 42: every change, before and after, for the search index.
      stream: StreamViewType.NEW_AND_OLD_IMAGES,
    });
    // Phase 61: the image gallery's sparse index. Only messages with an image
    // carry `imageAt` (`<epochMs>#<messageId>`; see @mindfultech/shared
    // gallery.ts), so only they are in it: the viewer's window reads images,
    // never text. It projects what the viewer shows, not the whole message.
    this.messages.addGlobalSecondaryIndex({
      indexName: IMAGE_INDEX,
      partitionKey: { name: "channelId", type: AttributeType.STRING },
      sortKey: { name: IMAGE_AT_ATTRIBUTE, type: AttributeType.STRING },
      projectionType: ProjectionType.INCLUDE,
      nonKeyAttributes: ["messageId", "userId", "createdAt", "attachments"],
    });

    this.connections = new Table(this, "Connections", {
      ...common,
      tableName: `slack-${props.stage}-connections`,
      partitionKey: { name: "connectionId", type: AttributeType.STRING },
      timeToLiveAttribute: "ttl",
    });

    this.channels = new Table(this, "Channels", {
      ...common,
      tableName: `slack-${props.stage}-channels`,
      partitionKey: { name: "channelId", type: AttributeType.STRING },
    });

    // Directory of everyone who has signed in: email + display name (Phase 5.1).
    this.users = new Table(this, "Users", {
      ...common,
      tableName: `slack-${props.stage}-users`,
      partitionKey: { name: "userId", type: AttributeType.STRING },
    });

    this.boards = new Table(this, "Boards", {
      ...common,
      tableName: `slack-${props.stage}-boards`,
      partitionKey: { name: "boardId", type: AttributeType.STRING },
      sortKey: { name: "sk", type: AttributeType.STRING },
    });
    // "Which boards is this user on?": one membership row per member.
    this.boards.addGlobalSecondaryIndex({
      indexName: "byUser",
      partitionKey: { name: "userId", type: AttributeType.STRING },
      sortKey: { name: "boardId", type: AttributeType.STRING },
      projectionType: ProjectionType.KEYS_ONLY,
    });

    this.tasks = new Table(this, "Tasks", {
      ...common,
      tableName: `slack-${props.stage}-tasks`,
      partitionKey: { name: "taskId", type: AttributeType.STRING },
    });
    this.pushSubscriptions = new Table(this, "PushSubscriptions", {
      ...common,
      tableName: `slack-${props.stage}-push-subscriptions`,
      partitionKey: { name: "userId", type: AttributeType.STRING },
      // sha256(endpoint): a user can have several devices.
      sortKey: { name: "sk", type: AttributeType.STRING },
    });

    this.tasks.addGlobalSecondaryIndex({
      indexName: "byBoard",
      partitionKey: { name: "boardId", type: AttributeType.STRING },
      sortKey: { name: "createdAt", type: AttributeType.NUMBER },
      projectionType: ProjectionType.ALL,
    });

    this.events = new Table(this, "Events", {
      ...common,
      tableName: `slack-${props.stage}-events`,
      partitionKey: { name: "eventId", type: AttributeType.STRING },
    });
    // "What's on the calendar between these dates?": one query per year the range spans.
    this.events.addGlobalSecondaryIndex({
      indexName: "byYear",
      partitionKey: { name: "year", type: AttributeType.STRING },
      sortKey: { name: "startAt", type: AttributeType.NUMBER },
      projectionType: ProjectionType.ALL,
    });

    this.vacationBalances = new Table(this, "VacationBalances", {
      ...common,
      tableName: `slack-${props.stage}-vacation-balances`,
      partitionKey: { name: "userId", type: AttributeType.STRING },
      sortKey: { name: "year", type: AttributeType.STRING },
    });
    // Admins' overview: everyone's balance for a year.
    this.vacationBalances.addGlobalSecondaryIndex({
      indexName: "byYear",
      partitionKey: { name: "year", type: AttributeType.STRING },
      sortKey: { name: "userId", type: AttributeType.STRING },
      projectionType: ProjectionType.ALL,
    });

    this.meetingNotes = new Table(this, "MeetingNotes", {
      ...common,
      tableName: `slack-${props.stage}-meeting-notes`,
      partitionKey: { name: "userId", type: AttributeType.STRING },
      sortKey: { name: "sk", type: AttributeType.STRING },
    });
    // Phase 50: one person's notes in one meeting topic, newest first
    // (`topicKey` is `<userId>#<folded topic>`; only filed pointers have it).
    this.meetingNotes.addGlobalSecondaryIndex({
      indexName: "byTopic",
      partitionKey: { name: "topicKey", type: AttributeType.STRING },
      sortKey: { name: "sk", type: AttributeType.STRING },
      projectionType: ProjectionType.ALL,
    });

    this.noteDetails = new Table(this, "NoteDetails", {
      ...common,
      tableName: `slack-${props.stage}-note-details`,
      partitionKey: { name: "callId", type: AttributeType.STRING },
      sortKey: { name: "sk", type: AttributeType.STRING },
      // Phase 43: what Whisper heard in each clip goes after a week (the
      // transcript, polished minutes and questions have no expiry).
      timeToLiveAttribute: "expiresAt",
    });

    this.callRooms = new Table(this, "CallRooms", {
      ...common,
      tableName: `slack-${props.stage}-call-rooms`,
      partitionKey: { name: "channelId", type: AttributeType.STRING },
      timeToLiveAttribute: "expiresAt",
    });

    this.channelMedia = new Table(this, "ChannelMedia", {
      ...common,
      tableName: `slack-${props.stage}-channel-media`,
      partitionKey: { name: "channelId", type: AttributeType.STRING },
      sortKey: { name: "sk", type: AttributeType.STRING },
    });

    this.timeLog = new Table(this, "TimeLog", {
      ...common,
      tableName: `slack-${props.stage}-time-log`,
      partitionKey: { name: "channelId", type: AttributeType.STRING },
      sortKey: { name: "sk", type: AttributeType.STRING },
    });

    this.sales = new Table(this, "Sales", {
      ...common,
      tableName: `slack-${props.stage}-sales`,
      partitionKey: { name: "pk", type: AttributeType.STRING },
      sortKey: { name: "sk", type: AttributeType.STRING },
    });

    this.music = new Table(this, "Music", {
      ...common,
      tableName: `slack-${props.stage}-music`,
      partitionKey: { name: "roomId", type: AttributeType.STRING },
    });

    this.messageSearch = new Table(this, "MessageSearch", {
      ...common,
      tableName: `slack-${props.stage}-message-search`,
      partitionKey: { name: "channelId", type: AttributeType.STRING },
      sortKey: { name: "sk", type: AttributeType.STRING },
    });

    this.newsInsights = new Table(this, "NewsInsights", {
      ...common,
      tableName: `slack-${props.stage}-news-insights`,
      partitionKey: { name: "feed", type: AttributeType.STRING },
      sortKey: { name: "day", type: AttributeType.STRING },
    });

    // Phase 82: AI News' social sources (pk "SOURCE") and their posts
    // (pk "POST#<source>", newest last); posts expire two months after last seen.
    this.newsSocial = new Table(this, "NewsSocial", {
      ...common,
      tableName: `slack-${props.stage}-news-social`,
      partitionKey: { name: "pk", type: AttributeType.STRING },
      sortKey: { name: "sk", type: AttributeType.STRING },
      timeToLiveAttribute: "expiresAt",
    });

    // Phase 83: the WhatsApp bridge's own rows: each delivered message's id
    // (`msg#…`, so a retried delivery isn't posted twice) and each sent one's
    // (`out#…`, where its delivery reports go). All expire by themselves.
    this.whatsapp = new Table(this, "WhatsApp", {
      ...common,
      tableName: `slack-${props.stage}-whatsapp`,
      partitionKey: { name: "id", type: AttributeType.STRING },
      timeToLiveAttribute: "expiresAt",
    });

    // Phase 56: AI Tech Radar. One small table for both entities: blips
    // (`pk` = "BLIP") and the scanner's proposals (`pk` = "PROPOSAL"), `id` as
    // the sort key, so each list is one Query.
    this.techRadar = new Table(this, "TechRadar", {
      ...common,
      tableName: `slack-${props.stage}-tech-radar`,
      partitionKey: { name: "pk", type: AttributeType.STRING },
      sortKey: { name: "id", type: AttributeType.STRING },
    });

    this.skills = new Table(this, "Skills", {
      ...common,
      tableName: `slack-${props.stage}-skills`,
      partitionKey: { name: "skillId", type: AttributeType.STRING },
      sortKey: { name: "sk", type: AttributeType.STRING },
    });

    this.vaultKey = new Key(this, "VaultKey", {
      alias: `alias/slack-${props.stage}-vault`,
      description: "MindfulTech Slack Vault: encrypts the team's stored passwords",
      enableKeyRotation: true,
      // Deleting the key would make every stored password unreadable: prod keeps it.
      removalPolicy: removalPolicyFor(props.stage),
      pendingWindow: Duration.days(30),
    });
    this.vault = new Table(this, "Vault", {
      ...common,
      tableName: `slack-${props.stage}-vault`,
      partitionKey: { name: "secretId", type: AttributeType.STRING },
      encryption: TableEncryption.AWS_MANAGED,
      pointInTimeRecoverySpecification: { pointInTimeRecoveryEnabled: true },
      deletionProtection: props.stage === "prod",
    });
  }
}
