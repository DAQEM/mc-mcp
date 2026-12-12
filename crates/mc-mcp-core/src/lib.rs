pub mod bytecode;
pub mod hooks;
pub mod java_ast;
pub mod loader_meta;
pub mod model;
pub mod resources;

#[cfg(test)]
mod tests {
    use super::*;
    use ristretto_classfile::{
        ClassAccessFlags, ClassFile, ConstantPool, Field, FieldAccessFlags, FieldType, BaseType,
        Method, MethodAccessFlags, Version,
    };

    #[test]
    fn parses_java25_record_and_sealed_interface() {
        let src = r#"
package com.daqem.knot.api;

import java.util.List;

/**
 * Sealed platform contract for Knot.
 */
public sealed interface PlatformEvent permits TickEvent {
    int priority();
}

/**
 * Immutable Java 25 record event.
 */
public record TickEvent(long gameTime, String dimension) implements PlatformEvent {
    @Override
    public int priority() {
        return 10;
    }
}
"#;
        let parsed = java_ast::parse_java_source("com/daqem/knot/api/PlatformEvent.java", src)
            .expect("parse java");
        assert_eq!(parsed.package_name.as_deref(), Some("com.daqem.knot.api"));

        let iface = parsed
            .symbols
            .iter()
            .find(|s| s.fqcn == "com.daqem.knot.api.PlatformEvent" && s.member_name.is_none())
            .expect("sealed interface symbol");
        assert_eq!(iface.kind, "interface");
        assert!(iface.signature.contains("sealed interface PlatformEvent"));
        assert!(
            iface
                .javadoc
                .as_deref()
                .unwrap_or("")
                .contains("Sealed platform contract")
        );

        let rec = parsed
            .symbols
            .iter()
            .find(|s| s.fqcn == "com.daqem.knot.api.TickEvent" && s.member_name.is_none())
            .expect("record symbol");
        assert_eq!(rec.kind, "record");
        assert_eq!(rec.super_fqcn.as_deref(), Some("java.lang.Record"));
        assert!(
            rec.interfaces
                .contains(&"com.daqem.knot.api.PlatformEvent".to_string())
        );

        assert!(
            parsed
                .symbols
                .iter()
                .any(|s| s.fqcn == "com.daqem.knot.api.TickEvent"
                    && s.member_name.as_deref() == Some("gameTime")
                    && s.kind == "field")
        );
        assert!(
            parsed
                .symbols
                .iter()
                .any(|s| s.fqcn == "com.daqem.knot.api.TickEvent"
                    && s.member_name.as_deref() == Some("priority")
                    && s.kind == "method")
        );
    }

    #[test]
    fn parses_mixin_annotations_accurately() {
        let src = r#"
package com.example.nomi.mixin;

import net.minecraft.world.entity.player.Player;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.gen.Accessor;
import org.spongepowered.asm.mixin.gen.Invoker;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

@Mixin(Player.class)
public abstract class PlayerMixin {
    @Shadow
    private int sleepCounter;

    @Accessor("sleepCounter")
    public abstract int nomi$getSleepCounter();

    @Invoker("jumpFromGround")
    public abstract void nomi$jump();

    @Inject(method = "tick()V", at = @At("HEAD"))
    private void onTick(CallbackInfo ci) {}
}
"#;
        let hooks = hooks::extract_mixin_hooks_from_java(
            "common/src/main/java/com/example/nomi/mixin/PlayerMixin.java",
            src,
            "common",
        )
        .expect("extract mixin hooks");

        assert!(hooks.iter().any(|h| {
            h.hook_kind == "mixin"
                && h.target_fqcn == "net.minecraft.world.entity.player.Player"
                && h.target_member.is_none()
        }));
        assert!(hooks.iter().any(|h| {
            h.target_member.as_deref() == Some("sleepCounter")
                && h.metadata["annotation"] == "Shadow"
        }));
        assert!(hooks.iter().any(|h| {
            h.target_member.as_deref() == Some("sleepCounter")
                && h.metadata["annotation"] == "Accessor"
        }));
        assert!(hooks.iter().any(|h| {
            h.target_member.as_deref() == Some("jumpFromGround")
                && h.metadata["annotation"] == "Invoker"
        }));
        assert!(hooks.iter().any(|h| {
            h.target_member.as_deref() == Some("tick")
                && h.target_descriptor.as_deref() == Some("()V")
                && h.metadata["annotation"] == "Inject"
        }));
    }

    #[test]
    fn parses_fabric_access_widener_v2() {
        let aw = r#"
accessWidener v2 named
# Make Level tickable
accessible class net/minecraft/world/level/Level
extendable method net/minecraft/world/entity/player/Player tick ()V
transitive-mutable field net/minecraft/world/entity/player/Player sleepCounter I
"#;
        let hooks = hooks::parse_access_widener("nomi.accesswidener", aw, "fabric");
        assert_eq!(hooks.len(), 3);
        assert_eq!(hooks[0].target_fqcn, "net.minecraft.world.level.Level");
        assert_eq!(hooks[0].metadata["access"], "accessible");
        assert_eq!(hooks[1].target_member.as_deref(), Some("tick"));
        assert_eq!(hooks[1].target_descriptor.as_deref(), Some("()V"));
        assert_eq!(hooks[2].metadata["transitive"], true);
        assert_eq!(hooks[2].metadata["access"], "mutable");
        assert_eq!(hooks[2].target_descriptor.as_deref(), Some("I"));
    }

    #[test]
    fn parses_neoforge_access_transformer() {
        let at = r#"
# Expose player internals
public net.minecraft.world.entity.player.Player
public-f net.minecraft.world.entity.player.Player sleepCounter
protected net.minecraft.world.entity.player.Player tick()V
public net.minecraft.world.level.Level *()
"#;
        let hooks = hooks::parse_access_transformer("META-INF/accesstransformer.cfg", at, "neoforge");
        assert_eq!(hooks.len(), 4);
        assert_eq!(hooks[0].target_fqcn, "net.minecraft.world.entity.player.Player");
        assert!(hooks[0].target_member.is_none());
        assert_eq!(hooks[1].target_member.as_deref(), Some("sleepCounter"));
        assert_eq!(hooks[1].metadata["modifier"], "public-f");
        assert_eq!(hooks[2].target_member.as_deref(), Some("tick"));
        assert_eq!(hooks[2].target_descriptor.as_deref(), Some("()V"));
        assert_eq!(hooks[3].target_member.as_deref(), Some("*()"));
    }

    #[test]
    fn parses_fabric_mod_json_and_neoforge_mods_toml() {
        let fabric_json = r#"{
            "schemaVersion": 1,
            "id": "nomi",
            "version": "1.0.0",
            "entrypoints": {
                "main": ["com.example.nomi.fabric.NomiFabric"],
                "client": [{"value": "com.example.nomi.fabric.NomiFabricClient"}]
            },
            "mixins": ["nomi.mixins.json", {"config": "nomi-fabric.mixins.json"}],
            "accessWidener": "nomi.accesswidener"
        }"#;
        let (fmeta, fhooks) =
            loader_meta::parse_fabric_mod_json("fabric.mod.json", fabric_json).expect("fabric meta");
        assert_eq!(fmeta.id, "nomi");
        assert_eq!(fmeta.access_widener.as_deref(), Some("nomi.accesswidener"));
        assert_eq!(fmeta.mixins.len(), 2);
        assert!(fhooks.iter().any(|h| h.target_fqcn == "com.example.nomi.fabric.NomiFabric"));

        let neo_toml = r#"
modLoader="javafml"
loaderVersion="[4,)"
license="MIT"

[[mods]]
modId="nomi"
version="1.0.0"
displayName="Nomi"

[[mixins]]
config="nomi.mixins.json"

[[accessTransformers]]
file="META-INF/accesstransformer.cfg"
"#;
        let (nmeta, nhooks) =
            loader_meta::parse_neoforge_mods_toml("META-INF/neoforge.mods.toml", neo_toml)
                .expect("neoforge meta");
        assert_eq!(nmeta.mod_ids, vec!["nomi"]);
        assert_eq!(nmeta.mixins, vec!["nomi.mixins.json"]);
        assert_eq!(
            nmeta.access_transformers,
            vec!["META-INF/accesstransformer.cfg"]
        );
        assert_eq!(nhooks.len(), 3);
    }

    #[test]
    fn parses_java25_bytecode_classfile() {
        let mut cp = ConstantPool::default();
        let this_cls = cp.add_class("net/minecraft/world/entity/player/Player").unwrap();
        let super_cls = cp.add_class("net/minecraft/world/entity/LivingEntity").unwrap();
        let field_name = cp.add_utf8("sleepCounter").unwrap();
        let field_desc = cp.add_utf8("I").unwrap();
        let method_name = cp.add_utf8("tick").unwrap();
        let method_desc = cp.add_utf8("()V").unwrap();

        let cf = ClassFile {
            version: Version::Java25 { minor: 0 },
            constant_pool: cp,
            access_flags: ClassAccessFlags::PUBLIC | ClassAccessFlags::SUPER,
            this_class: this_cls,
            super_class: super_cls,
            interfaces: vec![],
            fields: vec![Field {
                access_flags: FieldAccessFlags::PRIVATE,
                name_index: field_name,
                descriptor_index: field_desc,
                field_type: FieldType::Base(BaseType::Int),
                attributes: vec![],
            }],
            methods: vec![Method {
                access_flags: MethodAccessFlags::PUBLIC,
                name_index: method_name,
                descriptor_index: method_desc,
                attributes: vec![],
            }],
            attributes: vec![],
            code_source_url: None,
        };

        let mut bytes = Vec::new();
        cf.to_bytes(&mut bytes).expect("serialize classfile");

        let info = bytecode::inspect_class_bytes(&bytes).expect("inspect Java 25 bytecode");
        assert_eq!(info.fqcn, "net.minecraft.world.entity.player.Player");
        assert_eq!(info.java_version_label, "Java 25");
        assert_eq!(
            info.super_fqcn.as_deref(),
            Some("net.minecraft.world.entity.LivingEntity")
        );
        assert_eq!(info.fields.len(), 1);
        assert_eq!(info.fields[0].descriptor, "I");
        assert_eq!(info.methods.len(), 1);
        assert_eq!(info.methods[0].name, "tick");
        assert_eq!(info.methods[0].descriptor, "()V");

        let syms = bytecode::parse_class_bytes_to_symbols(&bytes, "").expect("parse symbols");
        assert_eq!(syms.len(), 3);
    }

    #[test]
    fn parses_service_loader_and_resources() {
        let sl = hooks::parse_service_loader_file(
            "fabric/src/main/resources/META-INF/services/com.daqem.knot.PlatformHelper",
            "# fabric binding\ncom.daqem.knot.fabric.FabricPlatformHelper\n",
            "fabric",
        );
        assert_eq!(sl.len(), 1);
        assert_eq!(sl[0].target_fqcn, "com.daqem.knot.PlatformHelper");
        assert_eq!(
            sl[0].target_member.as_deref(),
            Some("com.daqem.knot.fabric.FabricPlatformHelper")
        );

        let lang = resources::extract_resource_from_file(
            "assets/nomi/lang/en_us.json",
            Some(r#"{"item.nomi.wand": "Nomi Wand", "block.nomi.altar": "Altar"}"#),
        )
        .expect("lang resource");
        assert_eq!(lang.namespace, "nomi");
        assert_eq!(lang.category, "lang");
        assert_eq!(lang.keys.len(), 2);
    }
}
