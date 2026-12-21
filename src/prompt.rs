//! Prepare agent input and durable attachment metadata from the same draft.
use crate::{
    acp::{
        MAX_IMAGE_ATTACHMENT_BYTES, PromptPart, format_byte_size, infer_mime_type, path_to_file_uri,
    },
    composer_suggest::extract_file_mentions,
    storage::{AttachmentKind, SavedAttachment},
};
use std::{
    collections::HashSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptSubmission {
    pub text: String,
    pub parts: Vec<PromptPart>,
    pub saved_attachments: Vec<SavedAttachment>,
}

impl PromptSubmission {
    pub fn prepare(
        text: &str,
        attachments: &[ComposerAttachment],
        cwd: &Path,
    ) -> Result<PromptSubmission, String> {
        let mut parts = Vec::new();
        let mut saved_attachments = Vec::new();
        let mut seen_paths: HashSet<PathBuf> = HashSet::new();

        if !text.is_empty() {
            parts.push(PromptPart::Text(text.to_owned()));
        }
        for att in attachments {
            parts.push(att.to_prompt_part()?);
            saved_attachments.push(att.to_saved_attachment());
            if let Some(path) = att.canonical_path() {
                seen_paths.insert(path.clone());
            }
        }
        for (display, canonical) in extract_file_mentions(text, cwd) {
            if seen_paths.insert(canonical.clone()) {
                let mime_type = infer_mime_type(&canonical).map(str::to_owned);
                parts.push(PromptPart::File {
                    path: canonical.clone(),
                    name: display.clone(),
                    mime_type: mime_type.clone(),
                });
                saved_attachments.push(SavedAttachment {
                    name: display,
                    kind: AttachmentKind::Mention,
                    path: Some(canonical.display().to_string()),
                    mime_type,
                    bytes: fs::metadata(&canonical)
                        .ok()
                        .filter(|m| m.is_file())
                        .map(|m| m.len()),
                });
            }
        }
        Ok(PromptSubmission {
            text: text.to_owned(),
            parts,
            saved_attachments,
        })
    }

    #[cfg(test)]
    pub fn text_only(text: impl Into<String>) -> Self {
        let text = text.into();
        let parts = if text.is_empty() {
            Vec::new()
        } else {
            vec![PromptPart::Text(text.clone())]
        };
        Self {
            text,
            parts,
            saved_attachments: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty() && self.saved_attachments.is_empty() && self.parts.is_empty()
    }

    pub fn title_source(&self) -> String {
        if !self.text.trim().is_empty() {
            self.text.clone()
        } else if let Some(first) = self.saved_attachments.first() {
            if self.saved_attachments.len() == 1 {
                format!("Attached {}", first.name)
            } else {
                format!("Attached {} files", self.saved_attachments.len())
            }
        } else {
            String::new()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComposerAttachment {
    File {
        path: PathBuf,
        name: String,
        is_image: bool,
        mime_type: Option<String>,
        bytes: Option<u64>,
    },
    ClipboardImage {
        id: u64,
        name: String,
        mime_type: String,
        png_bytes: Vec<u8>,
        size: (u32, u32),
    },
}

impl ComposerAttachment {
    pub fn display_name(&self) -> &str {
        match self {
            Self::File { name, .. } | Self::ClipboardImage { name, .. } => name,
        }
    }

    pub fn is_image(&self) -> bool {
        match self {
            Self::File { is_image, .. } => *is_image,
            Self::ClipboardImage { .. } => true,
        }
    }

    pub fn detail_label(&self) -> Option<String> {
        match self {
            Self::File { bytes, .. } => bytes.map(format_byte_size),
            Self::ClipboardImage {
                size, png_bytes, ..
            } => Some(format!(
                "{}×{} · {}",
                size.0,
                size.1,
                format_byte_size(png_bytes.len() as u64)
            )),
        }
    }

    pub fn help_text(&self) -> String {
        match self {
            Self::File { path, .. } => path.display().to_string(),
            Self::ClipboardImage {
                name,
                size,
                png_bytes,
                ..
            } => format!(
                "{name} ({}×{}, {})",
                size.0,
                size.1,
                format_byte_size(png_bytes.len() as u64)
            ),
        }
    }

    pub fn canonical_path(&self) -> Option<&PathBuf> {
        match self {
            Self::File { path, .. } => Some(path),
            Self::ClipboardImage { .. } => None,
        }
    }

    fn to_prompt_part(&self) -> Result<PromptPart, String> {
        match self {
            Self::File {
                path,
                name,
                is_image: true,
                mime_type,
                ..
            } => {
                let meta = fs::metadata(path)
                    .map_err(|e| format!("Cannot read image attachment {name}: {e}"))?;
                if !meta.is_file() {
                    return Err(format!("Image attachment {name} is not a regular file."));
                }
                if meta.len() > MAX_IMAGE_ATTACHMENT_BYTES as u64 {
                    return Err(format!(
                        "Image attachment {name} ({}) exceeds the {} limit.",
                        format_byte_size(meta.len()),
                        format_byte_size(MAX_IMAGE_ATTACHMENT_BYTES as u64),
                    ));
                }
                let file = fs::File::open(path)
                    .map_err(|e| format!("Cannot read image attachment {name}: {e}"))?;
                let mut data = Vec::new();
                file.take((MAX_IMAGE_ATTACHMENT_BYTES + 1) as u64)
                    .read_to_end(&mut data)
                    .map_err(|e| format!("Cannot read image attachment {name}: {e}"))?;
                if data.len() > MAX_IMAGE_ATTACHMENT_BYTES {
                    return Err(format!(
                        "Image attachment {name} exceeds the {} limit.",
                        format_byte_size(MAX_IMAGE_ATTACHMENT_BYTES as u64),
                    ));
                }
                Ok(PromptPart::Image {
                    name: name.clone(),
                    mime_type: mime_type
                        .clone()
                        .unwrap_or_else(|| "application/octet-stream".into()),
                    data,
                    uri: Some(path_to_file_uri(path)),
                })
            }
            Self::File {
                path,
                name,
                is_image: false,
                mime_type,
                ..
            } => Ok(PromptPart::File {
                path: path.clone(),
                name: name.clone(),
                mime_type: mime_type.clone(),
            }),
            Self::ClipboardImage {
                name,
                mime_type,
                png_bytes,
                ..
            } => Ok(PromptPart::Image {
                name: name.clone(),
                mime_type: mime_type.clone(),
                data: png_bytes.clone(),
                uri: None,
            }),
        }
    }

    fn to_saved_attachment(&self) -> SavedAttachment {
        match self {
            Self::File {
                path,
                name,
                is_image,
                mime_type,
                bytes,
            } => SavedAttachment {
                name: name.clone(),
                kind: if *is_image {
                    AttachmentKind::Image
                } else {
                    AttachmentKind::File
                },
                path: Some(path.display().to_string()),
                mime_type: mime_type.clone(),
                bytes: *bytes,
            },
            Self::ClipboardImage {
                name,
                mime_type,
                png_bytes,
                ..
            } => SavedAttachment {
                name: name.clone(),
                kind: AttachmentKind::Image,
                path: None,
                mime_type: Some(mime_type.clone()),
                bytes: Some(png_bytes.len() as u64),
            },
        }
    }
}

#[test]
fn image_attachment_rejects_special_files() {
    let image = ComposerAttachment::File {
        path: "/dev/null".into(),
        name: "special.png".into(),
        is_image: true,
        mime_type: None,
        bytes: None,
    };
    assert!(image.to_prompt_part().unwrap_err().contains("regular file"));
}
