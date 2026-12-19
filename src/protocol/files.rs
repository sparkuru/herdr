//! Optional JSON controls carried by the existing endpoint connection.
use serde::{Deserialize, Serialize};

pub(crate) const CAPABILITIES: [&str; 4] = [
    "files.list.v1",
    "files.read.v1",
    "files.git.v1",
    "files.search.v1",
];
pub(crate) const LOCAL_CAPABILITY: &str = "files.local.v1";
pub(crate) const SEARCH_OPTIONS: &str = "files.search.options.v1";
pub(crate) const LINK_PREVIEW: &str = "files.link.preview.v1";
pub(crate) const IMAGE_CHUNK: &str = "files.image.chunk.v1";
pub(crate) const IMAGE: &str = "files.image.v1";
pub(crate) const DOWNLOAD_MANIFEST: &str = "files.download.manifest.v1";
pub(crate) const GIT_DIFF: &str = "files.git.diff.v1";
pub(crate) const SEARCH_LITERAL: &str = "files.search.literal.v1";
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
    LinkPreview {
        params: crate::api::schema::PaneLinkActivateParams,
        url: String,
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
