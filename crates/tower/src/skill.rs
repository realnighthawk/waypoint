//! The skill that says when and how to use a person's devices, served with the tools (MCP's skills extension), so an agent has it by connecting
//! alone. Agents that can't take a skill have the instructions (mcp.rs).

use rmcp::model::{ReadResourceResult, Resource, ResourceContents, Skill, SkillFrontmatter, SkillResource, SkillResources};

const URI: &str = "skill://waypoint/SKILL.md";
const TEXT: &str = include_str!("../skills/waypoint/SKILL.md");

pub fn entry() -> Skill {
    let field = |name: &str| {
        let line = TEXT.lines().find_map(|l| l.strip_prefix(name)).expect("the skill's header has it");
        line.trim().trim_matches('"')
    };
    let files = vec![SkillResource::from_bytes(URI, TEXT.as_bytes())];
    Skill::new(URI, SkillFrontmatter::new(field("name:"), field("description:")), SkillResources::Files(files))
}

pub fn resource() -> Resource {
    let skill = entry();
    Resource::new(URI, skill.name()).with_description(skill.frontmatter.description.clone()).with_mime_type("text/markdown")
}

pub fn read(uri: &str) -> Option<ReadResourceResult> {
    (uri == URI).then(|| ReadResourceResult::new(vec![ResourceContents::text(TEXT, URI).with_mime_type("text/markdown")]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_skill_is_whole() {
        let skill = entry();
        skill.validate().unwrap();
        assert_eq!(skill.name(), "waypoint");
        assert!(skill.frontmatter.description.ends_with("not reachable."), "{}", skill.frontmatter.description);
        assert!(read(&skill.uri).is_some() && read("skill://other/SKILL.md").is_none());
    }
}
