use std::borrow::Cow;

use gpui::App;
use iris_core::index_query::{FileFormat, SoftwareFormat, TypeFilter};
use rust_i18n::t;
use serde::{Deserialize, Serialize};

use crate::settings::SettingsStore;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Industry {
    #[default]
    General,
    Office,
    Development,
    Design,
    Media,
    Architecture,
    Data,
    Geospatial,
    Custom,
}

enum Preset {
    Category(TypeFilter),
    Software(SoftwareFormat),
}

impl Industry {
    pub(crate) const ALL: [Self; 9] = [
        Self::General,
        Self::Custom,
        Self::Office,
        Self::Development,
        Self::Design,
        Self::Media,
        Self::Architecture,
        Self::Data,
        Self::Geospatial,
    ];

    pub(crate) fn current(cx: &App) -> Self {
        SettingsStore::try_global(cx).map_or_else(Self::default, |store| {
            store.read(cx).settings.search_industry
        })
    }

    pub(crate) fn label(self) -> Cow<'static, str> {
        match self {
            Self::General => t!("onboarding.industry_general"),
            Self::Office => t!("onboarding.industry_office"),
            Self::Development => t!("onboarding.industry_development"),
            Self::Design => t!("onboarding.industry_design"),
            Self::Media => t!("onboarding.industry_media"),
            Self::Architecture => t!("onboarding.industry_architecture"),
            Self::Data => t!("onboarding.industry_data"),
            Self::Geospatial => t!("onboarding.industry_geospatial"),
            Self::Custom => t!("onboarding.industry_custom"),
        }
    }

    pub(crate) fn formats(self) -> impl Iterator<Item = FileFormat> {
        use Preset::{Category, Software};
        use SoftwareFormat::{
            AudioProject, Bim, Cad, CodeEditor, Dataset, Gis, Model3d, Notebook, Pdf, Presentation,
            Publishing, RasterEditor, Spreadsheet, VectorEditor, VideoMedia, VideoProject,
            WordProcessor,
        };
        use TypeFilter::{Archive, Audio, Document, Image, Video};

        let presets: &[Preset] = match self {
            Self::General => &[
                Category(Document),
                Category(Image),
                Category(Video),
                Category(Audio),
            ],
            Self::Office => &[
                Software(WordProcessor),
                Software(Spreadsheet),
                Software(Presentation),
                Software(Pdf),
            ],
            Self::Development => &[
                Software(CodeEditor),
                Software(Notebook),
                Software(Dataset),
                Category(Archive),
            ],
            Self::Design => &[
                Software(RasterEditor),
                Software(VectorEditor),
                Software(Publishing),
                Category(Image),
                Software(Pdf),
            ],
            Self::Media => &[
                Software(VideoProject),
                Software(AudioProject),
                Software(VideoMedia),
                Category(Audio),
            ],
            Self::Architecture => &[
                Software(Cad),
                Software(Bim),
                Software(Model3d),
                Software(Pdf),
            ],
            Self::Data => &[Software(Dataset), Software(Spreadsheet), Software(Notebook)],
            Self::Geospatial => &[Software(Gis), Software(Cad), Software(Dataset)],
            Self::Custom => &[],
        };
        presets.iter().map(|preset| match preset {
            Category(kind) => FileFormat::Category(*kind),
            Software(kind) => FileFormat::Software(*kind),
        })
    }
}
