//! Fitted outfit textures, sharing the Full-Body V1 rig and attachment order.

use crate::asset_runtime::AssetRuntime;

use super::attachment_calib::RigidAttachId::*;
use super::full_body::{
    FullBodyAppearance, FullBodyAppearance::*, FullBodyLayer, FullBodyLayer::*,
};

macro_rules! outfit_art {
    ($(($appearance:ident, $layer:pat, $id:literal)),+ $(,)?) => {
        const ASSETS: &[(&str, &[u8])] = &[
            $((
                $id,
                include_bytes!(concat!(
                    "../../../../Graphic/character/authoring/full_body_v1/profession_outfits/parts/",
                    $id, ".png"
                )),
            )),+
        ];

        pub(super) fn asset_id(appearance: FullBodyAppearance, layer: FullBodyLayer) -> Option<&'static str> {
            match (appearance, layer) {
                $(($appearance, $layer) => Some($id),)+
                _ => None,
            }
        }
    };
}

outfit_art!(
    (Archer, Rigid(ClothVest), "archer_torso"),
    (Archer, NearArm, "archer_sleeve_near"),
    (Archer, FarArm, "archer_sleeve_far"),
    (Archer, Rigid(LeatherChest), "archer_chest"),
    (Archer, Rigid(Pauldron), "archer_pauldron"),
    (Archer, Rigid(Bracer), "archer_bracer"),
    (Archer, Rigid(BeltTunic), "archer_waist"),
    (Mage, Rigid(MageTunic), "mage_torso"),
    (Mage, NearArm, "mage_sleeve_near"),
    (Mage, FarArm, "mage_sleeve_far"),
    (Mage, Rigid(Mantle), "mage_mantle"),
    (Mage, Rigid(BeltTunic), "mage_waist"),
    (Fighter, Rigid(ClothVest), "fighter_torso"),
    (Fighter, NearArm, "fighter_sleeve_near"),
    (Fighter, FarArm, "fighter_sleeve_far"),
    (Fighter, Rigid(LeatherChest), "fighter_chest"),
    (Fighter, Rigid(Pauldron), "fighter_pauldron"),
    (Fighter, Rigid(PauldronFar), "fighter_pauldron_far"),
    (Fighter, Rigid(Bracer), "fighter_bracer"),
    (Fighter, Rigid(BracerFar), "fighter_bracer_far"),
    (Fighter, Rigid(BeltTunic), "fighter_waist"),
    (Fighter, Rigid(GreaveNear), "fighter_greave_near"),
    (Fighter, Rigid(GreaveFar), "fighter_greave_far"),
);

#[cfg(test)]
pub(super) const COUNT: usize = ASSETS.len();

pub(super) fn register(assets: &mut AssetRuntime, prefix: &str) -> Result<(), String> {
    for &(id, png) in ASSETS {
        assets.register_png(&format!("{prefix}{id}"), png)?;
    }
    Ok(())
}
