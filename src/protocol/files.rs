//! Optional JSON controls carried by the existing endpoint connection.
pub(crate) mod edit;
pub(crate) mod notes;
pub(crate) mod resume;

use serde::{Deserialize, Serialize};

pub(crate) const CAPABILITIES: [&str; 4] = [
    "files.list.v1",
    "files.read.v1",
    "files.git.v1",
    "files.search.v1",
];
pub(crate) const LOCAL_CAPABILITY: &str = "files.local.v1";
pub(crate) const WATCH: &str = "files.watch.v1";
pub(crate) const WATCH_LIMIT: usize = 128;
pub(crate) const SEARCH_OPTIONS: &str = "files.search.options.v1";
pub(crate) const LINK_IMAGE: &str = "files.link.image.chunk.v1";
pub(crate) const GIF: &str = "files.image.gif.v1";
pub(crate) const LINK_PREVIEW: &str = "files.link.preview.v1";
/// An independently authorized, versioned document opened from a terminal link.
pub(crate) const LINK_EDIT: &str = "files.link.edit.v1";
pub(crate) const IMAGE_CHUNK: &str = "files.image.chunk.v1";
pub(crate) const IMAGE: &str = "files.image.v1";
pub(crate) const DOWNLOAD_MANIFEST: &str = "files.download.manifest.v1";
pub(crate) const GIT_DIFF: &str = "files.git.diff.v1";
pub(crate) const SEARCH_LITERAL: &str = "files.search.literal.v1";
pub(crate) const PATH_BATCH: &str = "files.path.batch.v1";
pub(crate) const PATH_CAPABILITY: &str = "files.path.v1";
pub(crate) const REQUEST: &str = "endpoint.files.request.v1";
pub(crate) const RESPONSE: &str = "endpoint.files.response.v1";
pub(crate) const REQUEST_LIMIT: usize = 16 * 1024;
pub(crate) const LIMIT: usize = 512 * 1024;
// Keep room for the JSON reply envelope for both legacy whole images and chunks.
pub(crate) const IMAGE_BASE64_LIMIT: usize = LIMIT - 4 * 1024;
pub(crate) const IMAGE_LIMIT: usize = IMAGE_BASE64_LIMIT / 4 * 3;
pub(crate) const IMAGE_CHUNK_SIZE: usize = IMAGE_LIMIT;
pub(crate) const IMAGE_TOTAL_LIMIT: usize = 10 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Query {
    DownloadManifest {
        paths: Vec<String>,
    },
    Tools,
    SearchTools,
    SearchOptions {
        query: String,
        case_sensitive: bool,
        whole_word: bool,
        regex: bool,
    },
    SearchLiteral {
        query: String,
    },
    List {
        path: String,
        offset: usize,
    },
    Read {
        path: String,
    },
    GifChunk {
        path: String,
        offset: u64,
    },
    ImageChunk {
        path: String,
        offset: u64,
    },
    Image {
        path: String,
    },
    Git,
    Diff {
        path: String,
        staged: bool,
    },
    Search {
        query: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Item {
    pub path: String,
    pub dir: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DownloadItem {
    pub path: String,
    pub dir: bool,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Data {
    DownloadManifest {
        items: Vec<DownloadItem>,
    },
    SearchTools {
        git: bool,
        search: bool,
        literal: bool,
    },
    Tools {
        git: bool,
        search: bool,
    },
    List {
        items: Vec<Item>,
        more: bool,
    },
    ImageChunk {
        modified: Option<std::time::Duration>,
        base64: String,
        total: u64,
        offset: u64,
    },
    Image {
        base64: String,
    },
    Text {
        lines: Vec<String>,
        truncated: bool,
    },
    Diff {
        lines: Vec<String>,
        truncated: bool,
        changes: Vec<(String, String)>,
    },
    Git {
        changes: Vec<(String, String)>,
    },
    Search {
        matches: Vec<(String, usize, String)>,
        truncated: bool,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Request {
    pub boot: String,
    pub id: u64,
    pub action: Action,
}
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Action {
    Notes(notes::Command),
    ResumeContext,
    Resume {
        batch: u64,
        operation: u64,
        command: Box<resume::Command>,
    },
    // Some(paths) opens a subscription, including "" for the root.
    // None waits for the next batch. Some([]) releases the subscription.
    Watch {
        token: u64,
        subscription: u64,
        directories: Option<Vec<String>>,
    },
    Edit {
        token: u64,
        step: edit::Step,
    },
    Batch {
        batch: u64,
        operation: u64,
        request: BatchRequest,
    },
    LinkImageChunk {
        params: crate::api::schema::PaneLinkActivateParams,
        url: String,
        offset: u64,
        gif: bool,
    },
    LinkPreview {
        params: crate::api::schema::PaneLinkActivateParams,
        url: String,
    },
    LinkPreviewBound {
        params: crate::api::schema::PaneLinkActivateParams,
        url: String,
    },
    LinkEditOpen {
        params: crate::api::schema::PaneLinkActivateParams,
        url: String,
        ticket: u64,
    },
    LinkEdit {
        grant: u64,
        step: edit::Step,
    },
    Command {
        token: u64,
        text: String,
        execute: bool,
    },
    InsertStaged {
        token: u64,
        operations: Vec<u64>,
    },
    CopyStaged {
        token: u64,
        operation: u64,
    },
    Transfer {
        token: u64,
        operation: u64,
        step: Transfer,
    },
    Cancel,
    Context,
    LocalContext,
    LocalPin {
        token: u64,
        pinned: bool,
        path: Option<String>,
    },
    LocalFetch {
        token: u64,
        query: Query,
    },
    Pin {
        token: u64,
        pinned: bool,
    },
    Fetch {
        token: u64,
        query: Query,
    },
    Path {
        token: u64,
        selection: PathSelection,
    },
    // Ordered root-relative names. Always insert absolute arguments in one paste.
    PathBatch {
        token: u64,
        paths: Vec<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PathSelection {
    pub path: String,
    pub absolute: bool,
    pub insert: bool,
}
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Reply {
    pub id: u64,
    pub result: Result<Payload, String>,
}
#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Payload {
    Notes(notes::Reply),
    ResumeContext {
        token: u64,
        root: String,
        pinned: bool,
        runtime: Option<Commitment>,
    },
    Resumed(Box<resume::Response>),
    Invalidated(Vec<String>),
    Edit(edit::Response),
    LinkEditOpened {
        grant: u64,
        document: edit::Response,
    },
    BoundLinkPreview {
        ticket: u64,
        data: Data,
    },
    BatchAccepted,
    Transfer(Receipt),
    Context {
        token: u64,
        root: String,
        pinned: bool,
    },
    Data(Data),
    CopyPath(String),
    PathQueued,
}

pub(crate) const COMMAND: &str = "files.command.v1";
pub(crate) const STAGE: &str = "files.stage.v1";
pub(crate) const DOWNLOAD: &str = "files.download.v1";
pub(crate) const UPLOAD_TREE: &str = "files.upload.tree.v1";
pub(crate) const UPLOAD_LIMIT: u64 = 256 * 1024 * 1024;
pub(crate) const UPLOAD_ITEMS: usize = 4096;
pub(crate) const UPLOAD: &str = "files.upload.v1";
// Encoded uploads must fit the existing 16 KiB Files control envelope.
pub(crate) const CHUNK: usize = 8192;

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Transfer {
    Stage { name: String, size: u64 },
    Download { path: String },
    Upload { path: String, size: u64 },
    Read { offset: u64 },
    Write { offset: u64, bytes: String },
    Finish { offset: u64 },
    Cancel,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Receipt {
    Staged { path: String },
    Ready { size: u64 },
    Chunk { offset: u64, bytes: String },
    Written { offset: u64 },
    Finished,
    Cancelled,
}

/// Separate JSON operation. Never interpret a legacy Transfer as a batch step.
pub(crate) const BATCH: &str = "files.transfer.batch.v1";
pub(crate) type Commitment = [u8; 32];

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum BatchRequest {
    Select {
        // Only the first item may establish a grant, under the focused token.
        token: Option<u64>,
        item: BatchItem,
        remaining: Commitment,
    },
    CreateDirectory,
    Step(Transfer),
    Release,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum BatchItem {
    Download(String),
    File(String, u64),
    Directory(String),
    Upload(String),
    UploadDirectory(String),
    UploadFile(String, u64, Commitment),
}

impl BatchItem {
    // The confirmed queue can exceed the request limit. Commit to its exact
    // order in the first request, then reveal one preimage per item. Local
    // paths stay on the client. A zero tail terminates the chain.
    pub(crate) fn commit(&self, operation: u64, remaining: Commitment) -> Commitment {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new()
            .chain_update(BATCH.as_bytes())
            .chain_update(operation.to_be_bytes())
            .chain_update(remaining);
        let (kind, path) = match self {
            Self::File(path, size) => {
                digest.update([3u8]);
                digest.update(size.to_be_bytes());
                return digest.chain_update(path.as_bytes()).finalize().into();
            }
            Self::UploadDirectory(path) => (4, path),
            Self::UploadFile(path, size, content) => {
                return digest
                    .chain_update([5u8])
                    .chain_update(size.to_be_bytes())
                    .chain_update(content)
                    .chain_update(path.as_bytes())
                    .finalize()
                    .into();
            }
            Self::Download(path) => (0u8, path),
            Self::Directory(path) => (1, path),
            Self::Upload(path) => (2, path),
        };
        digest
            .chain_update([kind])
            .chain_update(path.as_bytes())
            .finalize()
            .into()
    }
}
