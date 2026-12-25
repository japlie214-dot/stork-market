//! drawing_color.go: the colors the drawings' picker offers. Owner:
//! drawings.

use crate::model::Model;

pub const DRAWING_SWATCHES: [[&str; 10]; 8] = [
	["#FFFFFF", "#D1D4DC", "#B2B5BE", "#9598A1", "#787B86", "#5D606B", "#434651", "#2A2E39", "#131722", "#000000"],
	["#F23645", "#FF9800", "#FFEB3B", "#4CAF50", "#089981", "#00BCD4", "#2962FF", "#673AB7", "#9C27B0", "#E91E63"],
	["#FCCBCE", "#FFE0B2", "#FFF9C4", "#C8E6C9", "#ACE5DC", "#B2EBF2", "#BBDEFB", "#D1C4E9", "#E1BEE7", "#F8BBD0"],
	["#F9A7AD", "#FFCC80", "#FFF59D", "#A5D6A7", "#70CCBD", "#80DEEA", "#90CAF9", "#B39DDB", "#CE93D8", "#F48FB1"],
	["#F77C85", "#FFB74D", "#FFF176", "#81C784", "#42BDA8", "#4DD0E1", "#64B5F6", "#9575CD", "#BA68C8", "#F06292"],
	["#F7525F", "#FFA726", "#FFEE58", "#66BB6A", "#22AB94", "#26C6DA", "#42A5F5", "#7E57C2", "#AB47BC", "#EC407A"],
	["#B22833", "#F57C00", "#FBC02D", "#388E3C", "#056656", "#0097A7", "#1848CC", "#512DA8", "#7B1FA2", "#C2185B"],
	["#801922", "#E65100", "#F57F17", "#1B5E20", "#00332A", "#006064", "#0C3299", "#311B92", "#4A148C", "#880E4F"],
];

impl Model {}
