//! Stable content identifiers, independent of menus and provider availability.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ContentKind {
    Posts,
    Videos,
    Photos,
    Media,
    Reels,
    Highlights,
    Stories,
    Profile,
    Albums,
    InstagramId,
}

impl ContentKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Posts => "Posts",
            Self::Videos => "Videos",
            Self::Photos => "Photos",
            Self::Media => "Media",
            Self::Reels => "Reels",
            Self::Highlights => "Highlights",
            Self::Stories => "Stories",
            Self::Profile => "Profile",
            Self::Albums => "Albums",
            Self::InstagramId => "Instagram_id",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "Posts" => Some(Self::Posts),
            "Videos" => Some(Self::Videos),
            "Photos" => Some(Self::Photos),
            "Media" => Some(Self::Media),
            "Reels" => Some(Self::Reels),
            "Highlights" => Some(Self::Highlights),
            "Stories" => Some(Self::Stories),
            "Profile" => Some(Self::Profile),
            "Albums" => Some(Self::Albums),
            "Instagram_id" => Some(Self::InstagramId),
            _ => None,
        }
    }
}
