/**
 * Backward-compatible barrel for the typed Tauri IPC surface.
 *
 * The implementation is split into domain modules under `./ipc/`:
 *   core       — shared bridge helpers and browser-fallback primitives
 *   chat       — conversations, messages, streaming, approvals, human help
 *   artifacts  — artifacts, versions, comments, export, doc streaming
 *   workspace  — projects, knowledge, attachments, browser, MCP, scheduler
 *   localAi    — providers, models, OAuth, Local AI, updater, settings
 *
 * Existing consumers keep importing from `./ipc` / `../lib/ipc` untouched.
 */
export {
  cancelChatStream,
  createConversation,
  deleteConversation,
  forkConversationFrom,
  listConversations,
  listMessages,
  onChatStream,
  onHumanHelpNeeded,
  onToolApprovalNeeded,
  respondToolApproval,
  resolveHumanHelp,
  searchWorkspace,
  sendChatMessage,
  truncateMessagesFrom,
  updateConversation,
} from "./ipc/chat";
export type { ToolApprovalNeededEvent } from "./ipc/chat";

export {
  addArtifactComment,
  createArtifact,
  deleteArtifact,
  deleteArtifactComment,
  duplicateArtifact,
  exportAndOpenArtifact,
  exportArtifact,
  getArtifact,
  listArtifactComments,
  listArtifactVersions,
  listArtifacts,
  onDocStream,
  openExternalUrl,
  openPathInDefaultApp,
  resolveArtifactComment,
  restoreArtifactVersion,
  streamDocDraft,
  updateArtifact,
  updateArtifactCmd,
} from "./ipc/artifacts";
export type { DocOutlineSection, ExportFormat } from "./ipc/artifacts";

export {
  addMemory,
  attachFileBytes,
  browserCaptureScreenshot,
  browserClose,
  browserEval,
  browserFetchMarkdown,
  browserHide,
  browserNavigate,
  browserOpen,
  browserSetBounds,
  checkMuseCodeAuth,
  createProject,
  createScheduledTask,
  createSkill,
  deleteAttachment,
  deleteMcpServer,
  deleteMemory,
  deleteProject,
  deleteScheduledTask,
  deleteSkill,
  getAppBootstrap,
  getUsageSummary,
  getWebSearchConfig,
  listAttachments,
  listMcpServers,
  listMemories,
  listProjects,
  listScheduledTasks,
  listSkills,
  onAgentUi,
  onSchedulerTaskDue,
  pickLocalFolder,
  pickLocalPdf,
  probeMcpServer,
  probeMcpServerById,
  readLocalPdf,
  runScheduledTaskNow,
  setMcpServerEnabled,
  setProjectMountMode,
  setScheduledTaskEnabled,
  setWebSearchProvider,
  testWebSearch,
  transcribeAudio,
  updateMemory,
  updateSkill,
  upsertMcpServer,
} from "./ipc/workspace";
export type {
  AgentUiEvent,
  Attachment,
  AttachmentRecord,
  BrowserCaptureResult,
  SchedulerTaskDueEvent,
} from "./ipc/workspace";

export {
  addManualModel,
  addProvider,
  bulkSetModelsEnabled,
  cancelLocalAiSetup,
  checkForUpdate,
  deleteProvider,
  deleteSecret,
  detectLocalProviders,
  getLocalAiStatus,
  getSettings,
  hasSecret,
  installUpdate,
  listProviders,
  onLocalAiProgress,
  onLocalAiStatus,
  rollbackLocalAi,
  onUpdateProgress,
  saveSecret,
  setModelEnabled,
  setSetting,
  setupLocalAi,
  startChatgptOauth,
  startLocalAi,
  startMistralVibeLogin,
  stopLocalAi,
  uninstallLocalAi,
  updateProvider,
  validateAndSyncModels,
} from "./ipc/localAi";
export type { UpdateProgressEvent, UpdateProviderInput } from "./ipc/localAi";
