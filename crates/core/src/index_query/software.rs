use super::TypeFilter;

/// File families used by related kinds of software, independent of Windows associations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoftwareFormat {
    /// Word processors and their templates.
    WordProcessor,
    /// Spreadsheet applications.
    Spreadsheet,
    /// Slide editors and their templates.
    Presentation,
    /// PDF viewers and editors.
    Pdf,
    /// Source files, configuration and markup for code editors.
    CodeEditor,
    /// Computational notebooks.
    Notebook,
    /// Tabular and structured data for analysis tools.
    Dataset,
    /// Editable raster graphics projects.
    RasterEditor,
    /// Editable vector graphics and source artwork.
    VectorEditor,
    /// Page layout and publishing projects.
    Publishing,
    /// Video editing, compositing and interchange projects.
    VideoProject,
    /// Audio editing and digital audio workstation projects.
    AudioProject,
    /// Video files used for editing and playback.
    VideoMedia,
    /// CAD drawings, parts and assemblies.
    Cad,
    /// Building information models and related projects.
    Bim,
    /// 3D models and scenes.
    Model3d,
    /// GIS projects, vector data and geospatial imagery.
    Gis,
}

impl SoftwareFormat {
    /// The software families offered by the format picker.
    pub const ALL: [Self; 17] = [
        Self::WordProcessor,
        Self::Spreadsheet,
        Self::Presentation,
        Self::Pdf,
        Self::CodeEditor,
        Self::Notebook,
        Self::Dataset,
        Self::RasterEditor,
        Self::VectorEditor,
        Self::Publishing,
        Self::VideoProject,
        Self::AudioProject,
        Self::VideoMedia,
        Self::Cad,
        Self::Bim,
        Self::Model3d,
        Self::Gis,
    ];

    // Keys are persisted in search queries and custom presets.
    #[expect(
        clippy::too_many_lines,
        reason = "one catalog of software types and their extensions"
    )]
    const fn definition(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::WordProcessor => (
                "word",
                &[
                    "doc", "docx", "docm", "dot", "dotx", "dotm", "odt", "ott", "rtf", "pages",
                    "wps", "wpt",
                ],
            ),
            Self::Spreadsheet => (
                "sheet",
                &[
                    "xls", "xlsx", "xlsm", "xlsb", "xlt", "xltx", "xltm", "ods", "ots", "numbers",
                    "et", "ett", "csv", "tsv",
                ],
            ),
            Self::Presentation => (
                "slides",
                &[
                    "ppt", "pptx", "pptm", "pps", "ppsx", "ppsm", "pot", "potx", "potm", "odp",
                    "otp", "key", "dps", "dpt",
                ],
            ),
            Self::Pdf => ("pdf", &["pdf"]),
            Self::CodeEditor => ("code", &["md", "markdown", "rst", "sql"]),
            Self::Notebook => ("notebook", &["ipynb", "rmd", "qmd"]),
            Self::Dataset => (
                "dataset",
                &[
                    "csv", "tsv", "parquet", "feather", "arrow", "avro", "orc", "json", "jsonl",
                    "ndjson", "sas7bdat", "sav", "dta", "rdata", "rds",
                ],
            ),
            Self::RasterEditor => (
                "raster",
                &[
                    "psd", "psb", "xcf", "kra", "ora", "afphoto", "pdn", "sai", "sai2",
                ],
            ),
            Self::VectorEditor => (
                "vector",
                &[
                    "ai", "svg", "svgz", "eps", "cdr", "afdesign", "sketch", "fig",
                ],
            ),
            Self::Publishing => (
                "publishing",
                &["indd", "idml", "indt", "indb", "afpub", "sla"],
            ),
            Self::VideoProject => (
                "video-project",
                &[
                    "prproj", "prel", "drp", "dra", "veg", "fcpxml", "fcpxmld", "aep", "aepx",
                    "kdenlive", "mlt", "osp",
                ],
            ),
            Self::AudioProject => (
                "audio-project",
                &[
                    "aup3", "aup", "als", "flp", "rpp", "sesx", "logicx", "band", "cpr",
                ],
            ),
            Self::VideoMedia => (
                "video-media",
                &["mxf", "mts", "m2ts", "3gp", "3g2", "vob", "r3d", "braw"],
            ),
            Self::Cad => (
                "cad",
                &[
                    "dwg",
                    "dxf",
                    "dwt",
                    "dgn",
                    "dwf",
                    "dwfx",
                    "sldprt",
                    "sldasm",
                    "slddrw",
                    "step",
                    "stp",
                    "igs",
                    "iges",
                    "f3d",
                    "f3z",
                    "ipt",
                    "iam",
                    "idw",
                    "catpart",
                    "catproduct",
                ],
            ),
            Self::Bim => (
                "bim",
                &[
                    "rvt", "rfa", "rte", "rft", "ifc", "ifczip", "ifcxml", "pln", "pla", "nwd",
                    "nwc", "nwf", "bcf", "bcfzip",
                ],
            ),
            Self::Model3d => (
                "3d",
                &[
                    "blend", "3ds", "max", "obj", "fbx", "stl", "3mf", "glb", "gltf", "skp", "3dm",
                    "c4d", "dae", "usd", "usda", "usdc", "usdz",
                ],
            ),
            Self::Gis => (
                "gis",
                &[
                    "gpkg", "shp", "geojson", "gml", "kml", "kmz", "qgs", "qgz", "aprx", "mxd",
                    "gdbtable", "tif", "tiff", "vrt", "las", "laz",
                ],
            ),
        }
    }

    pub(super) const fn keyword(self) -> &'static str {
        self.definition().0
    }

    pub(super) fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.keyword() == value)
    }

    pub(super) fn accepts(self, name: &str) -> bool {
        let existing_category = match self {
            Self::CodeEditor => Some(TypeFilter::Code),
            Self::VideoMedia => Some(TypeFilter::Video),
            _ => None,
        };
        existing_category.is_some_and(|kind| kind.accepts(name, false))
            || name.rsplit_once('.').is_some_and(|(stem, ext)| {
                !stem.is_empty()
                    && self
                        .definition()
                        .1
                        .iter()
                        .any(|allowed| ext.eq_ignore_ascii_case(allowed))
            })
    }
}
