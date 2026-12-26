//! The two marker families, with their codes.
//!
//! Both have a black border one cell wide round six by six cells. A code holds those cells row by row from the top left of the upright marker, the first one in the highest of 36 bits, and a white cell is a one.

/// The number of cells along one side of the coded square.
pub(crate) const CODED: usize = 6;
/// The number of cells along one side of the marker, its black border included.
pub const CELLS: usize = CODED + 2;
/// The number of cells in a code.
const BITS: u32 = 36;
/// The most wrong cells with which a code is still read. Any two codes of a family differ in at least 11 cells in every turn, so five would still be unambiguous. Fewer are allowed so that clutter does not pass for a marker.
const WRONG_MAX: u32 = 2;

/// A marker family.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Family {
    /// `DICT_6X6_250` of `ArUco`.
    Aruco6x6,
    /// `tag36h11` of `AprilTag`.
    Tag36h11,
}

/// A code that was read, and how it lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Read {
    pub(crate) family: Family,
    pub(crate) identifier: u32,
    /// How many quarter turns clockwise the marker was turned.
    pub(crate) turns: usize,
    pub(crate) wrong: u32,
}

impl Family {
    /// Both families.
    pub const ALL: [Self; 2] = [Self::Aruco6x6, Self::Tag36h11];

    /// The name by which signals and diagnostics refer to the family.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Aruco6x6 => "DICT_6X6_250",
            Self::Tag36h11 => "tag36h11",
        }
    }

    /// The family called `name`.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|family| family.name() == name)
    }

    const fn codes(self) -> &'static [u64] {
        match self {
            Self::Aruco6x6 => ARUCO_6X6_250,
            Self::Tag36h11 => TAG_36H11,
        }
    }

    /// The number of markers in the family, whose identifiers count from zero.
    #[must_use]
    pub const fn markers(self) -> u32 {
        self.codes().len() as u32
    }

    /// Whether each cell of the upright marker is white, row by row with the border, or `None` for an identifier that the family lacks.
    #[must_use]
    pub fn cells(self, identifier: u32) -> Option<[[bool; CELLS]; CELLS]> {
        let code = self.codes().get(identifier as usize)?;
        let mut cells = [[false; CELLS]; CELLS];
        for (row, line) in cells[1..=CODED].iter_mut().enumerate() {
            for (column, cell) in line[1..=CODED].iter_mut().enumerate() {
                *cell = code >> (BITS as usize - 1 - row * CODED - column) & 1 == 1;
            }
        }
        Some(cells)
    }
}

/// The code of a square that is turned back by a quarter, anticlockwise.
fn turned_back(code: u64) -> u64 {
    let mut turned = 0;
    for row in 0..CODED {
        for column in 0..CODED {
            // What stands in the last column of the first row ends in the first column of that row's place.
            let from = column * CODED + (CODED - 1 - row);
            turned = turned << 1 | (code >> (BITS as usize - 1 - from) & 1);
        }
    }
    turned
}

/// Finds the marker whose code differs least from `code` over every family and turn.
pub(crate) fn read(code: u64) -> Option<Read> {
    let mut best: Option<Read> = None;
    let mut turned = code;
    for turns in 0..4 {
        for family in Family::ALL {
            for (identifier, known) in family.codes().iter().enumerate() {
                let wrong = (known ^ turned).count_ones();
                if wrong <= WRONG_MAX && best.is_none_or(|best| wrong < best.wrong) {
                    best = Some(Read {
                        family,
                        identifier: identifier as u32,
                        turns,
                        wrong,
                    });
                }
            }
        }
        turned = turned_back(turned);
    }
    best
}

/// The codes of `DICT_6X6_250`.
#[rustfmt::skip]
const ARUCO_6X6_250: &[u64] = &[
    0x1_e3dd_82a6, 0x0_efba_3891, 0x1_5907_eacd, 0xc_91b3_069e, 0xd_607d_6e15, 0xd_8e8e_0e68,
    0x4_268b_41f5, 0x8_8a50_f29a, 0x3_07d5_24fd, 0x3_c2f3_4b3c, 0x4_5dfc_74e3, 0x4_8d85_b257,
    0x7_1055_8fc6, 0x8_6dcf_ad07, 0x8_d72a_93f6, 0xa_2b89_dcde, 0x0_9fd1_e9c4, 0x1_54db_d18f,
    0x3_00a3_10e2, 0x4_807e_fafd, 0x5_6df1_1db6, 0x6_6883_274c, 0x7_6e8c_b781, 0x9_a53d_9cf3,
    0xa_9cb8_4024, 0xc_6754_9490, 0xc_1d28_8941, 0xe_7480_852b, 0xe_a2fc_a848, 0xe_963b_77b1,
    0xf_a366_52af, 0x0_65bf_f7bd, 0x0_541d_72d6, 0x0_cf72_46a2, 0x1_338a_39eb, 0x1_5a89_3e74,
    0x3_a417_ee9e, 0x4_f11e_26c0, 0x5_30db_6d20, 0x5_89bf_ae34, 0x6_409e_8a0b, 0x6_0537_a891,
    0x6_1590_69ba, 0x6_bff7_8d7b, 0x7_0ad9_6a4f, 0x7_5846_f71a, 0x7_a951_92fc, 0x8_6097_60aa,
    0x8_a2d4_4c3f, 0x9_3eb7_8b14, 0x9_88da_84d4, 0x9_ede2_b3c8, 0xa_529e_07b8, 0xb_593b_855f,
    0xb_7f8e_426f, 0xb_c205_225e, 0xc_0448_7765, 0xc_4c32_4259, 0xc_5a91_bd8d, 0xc_e73e_6b2c,
    0xc_d0ca_6272, 0xc_9435_d44d, 0xc_fbe8_0f34, 0xe_57d1_5877, 0xe_fc68_58e9, 0xf_77ef_3772,
    0x2_ce43_f254, 0x2_bdcf_f4b3, 0x3_7c7d_dbda, 0xa_1a25_4e0f, 0xa_982c_1bb5, 0xd_81b4_9b08,
    0x0_3582_9f86, 0x0_7c40_95fc, 0x0_fe26_617b, 0x1_4483_6441, 0x1_0ad5_ffb7, 0x1_2829_553f,
    0x1_6e13_184c, 0x1_87a4_96b0, 0x1_ae88_6112, 0x1_913a_e0a1, 0x1_b67b_5a17, 0x2_5dc9_5f0b,
    0x2_8896_1f76, 0x3_3541_46aa, 0x3_1c16_c1f7, 0x3_3cb1_8c66, 0x3_ecfe_490f, 0x4_6451_8a3f,
    0x4_4ba7_0b67, 0x4_19c6_23e8, 0x4_8d19_14a1, 0x5_4f49_9f6d, 0x5_75a9_c813, 0x5_5835_5b2c,
    0x5_7b77_610f, 0x5_c343_6fe4, 0x5_c48f_c77e, 0x5_e6ee_f402, 0x5_f233_b6ff, 0x5_b742_a632,
    0x6_50fa_33ae, 0x6_5d31_75cc, 0x6_a9c2_45ae, 0x6_9c5f_3042, 0x6_9d24_84ea, 0x7_479e_2de6,
    0x7_2cf2_3eab, 0x7_7b1d_c414, 0x7_e0c0_7217, 0x7_a697_0647, 0x7_8b2d_8707, 0x7_9c58_5794,
    0x8_66f5_9fc6, 0x8_2f67_27f5, 0x8_54e2_f414, 0x9_a118_5934, 0x9_c716_0c97, 0x9_dd19_4fd8,
    0xa_21e1_2e38, 0xa_e701_c82c, 0xa_d012_19c1, 0xb_0351_f9ee, 0xb_64ad_80d4, 0xb_5373_14b4,
    0xb_eaac_7e3b, 0xb_b683_dbcf, 0xc_672f_72c1, 0xc_1e74_dbab, 0xc_b55e_e59d, 0xc_ba05_3724,
    0xd_0090_fcf1, 0xd_06c3_ad54, 0xd_3f12_0574, 0xe_6e33_b1a7, 0xe_3533_ea4a, 0xe_8068_eb14,
    0xe_c07c_0597, 0xe_af38_03da, 0xf_63b2_7d88, 0xf_3079_8379, 0xf_e4bb_a9b9, 0xa_ba57_d86b,
    0xc_0d16_25ab, 0x1_3ce7_bae7, 0x4_e81f_d617, 0x5_6e07_6320, 0x6_a708_a540, 0x7_2a89_8a18,
    0x8_15d4_2f80, 0xc_f4cc_3d5f, 0xd_6bb6_5864, 0xe_cd31_3a31, 0xf_521f_5207, 0xf_91fa_5df7,
    0x0_024f_47a7, 0x0_0084_d882, 0x0_43cc_2f29, 0x0_47b5_0211, 0x0_67ae_4c1d, 0x0_0aa9_68a3,
    0x0_4d13_8e94, 0x0_510a_80da, 0x0_140b_0007, 0x0_19d9_cee1, 0x0_8105_7e3b, 0x0_86b9_7b66,
    0x0_ee8b_860a, 0x0_b6c7_6b9b, 0x0_fdcb_98cb, 0x0_fcac_f3a0, 0x1_4249_fd98, 0x1_4072_01fd,
    0x1_5091_0d57, 0x1_35cd_7307, 0x1_1479_abb6, 0x1_cb9a_9238, 0x1_cdd0_7766, 0x1_f2e7_c24b,
    0x1_9664_2477, 0x1_957d_4c84, 0x1_fa8f_4f04, 0x1_b824_6ed8, 0x1_baee_10fe, 0x2_2a4b_63ca,
    0x2_2bf9_012f, 0x2_32c1_5b40, 0x2_55aa_966c, 0x2_7a5a_fa97, 0x2_5f40_e425, 0x2_8665_5cde,
    0x2_c427_e0e0, 0x2_ab97_cbd0, 0x2_946e_1d23, 0x2_da62_8410, 0x2_bfb2_09a6, 0x3_68cd_66bc,
    0x3_4877_77c7, 0x3_4dde_b840, 0x3_791f_76f1, 0x3_a228_e175, 0x3_e13b_d408, 0x3_c984_3ca2,
    0x3_9589_d179, 0x3_974d_aeeb, 0x3_f6db_c731, 0x3_d6bc_050c, 0x3_9ab2_7497, 0x4_6024_e25e,
    0x4_682b_a0bc, 0x4_2e9c_d5ae, 0x4_4c9b_7b3f, 0x4_0c7d_41e9, 0x4_6d2b_4cce, 0x4_3195_356b,
    0x4_122e_6dd9, 0x4_753a_59ab, 0x4_e1ef_1e08, 0x4_e4ac_0960, 0x4_e5fa_a06f, 0x4_a8d3_2943,
    0x4_9159_4b39, 0x4_d4dd_b621, 0x4_ba76_1e81, 0x4_9d48_3d8e, 0x5_6290_ef6c, 0x5_37ed_5ffc,
    0x5_5f5a_7afa, 0x5_5d5e_a64f, 0x5_81ba_b1da, 0x5_ebe9_26dd, 0x5_f10f_99b5, 0x5_d1ed_fa5c,
    0x5_f718_df02, 0x5_de11_e468, 0x6_033b_b247, 0x6_4581_afe1, 0x6_3c8d_da76, 0x6_1da3_d8fd,
    0x6_e3a2_2afa, 0x6_e610_5b71, 0x6_a89a_9e8c, 0x6_a972_24f5, 0x6_b12c_3801, 0x6_b684_b22a,
    0x6_f94c_1579, 0x6_da6f_ea0d, 0x6_feac_a457, 0x7_03d3_8a60,
];

/// The codes of `tag36h11`.
#[rustfmt::skip]
const TAG_36H11: &[u64] = &[
    0xd_5d62_8584, 0xd_97f1_8b49, 0xd_d280_910e, 0xe_479e_9c98, 0xe_bcbc_a822, 0xf_31da_b3ac,
    0x0_56a5_d085, 0x1_0652_e1d4, 0x2_2b1d_fead, 0x2_65ad_0472, 0x3_4fe9_1b86, 0x3_ff96_2cd5,
    0x4_3a25_329a, 0x4_74b4_385f, 0x4_e9d2_43e9, 0x5_2461_49ae, 0x5_997f_5538, 0x6_83bb_6c4c,
    0x6_be4a_7211, 0x7_e315_8eea, 0x8_1da4_94af, 0x8_5833_9a74, 0x8_cd51_a5fe, 0x9_f21c_c2d7,
    0xa_2cab_c89c, 0xa_dc58_d9eb, 0xb_16e7_dfb0, 0xb_8c05_eb3a, 0xd_25ef_139d, 0xd_607e_1962,
    0xe_4aba_3076, 0x2_dde6_a3da, 0x4_3d40_c678, 0x5_620b_e351, 0x6_4c47_fa65, 0x6_86d7_002a,
    0x6_c166_05ef, 0x6_fbf5_0bb4, 0x8_d06d_39dc, 0x9_f538_56b5, 0xa_df74_6dc9, 0xb_c9b0_84dd,
    0xd_290a_a77b, 0xd_9e28_b305, 0xe_4dd5_c454, 0xf_ad2f_e6f2, 0x1_81a8_151a, 0x2_6be4_2c2e,
    0x2_e102_37b8, 0x4_05cd_5491, 0x7_742e_ab1c, 0x8_5e6a_c230, 0x8_d388_cdba, 0x9_f853_ea93,
    0xc_41ea_2445, 0xc_f197_3594, 0x1_4a34_a333, 0x3_1eac_d15b, 0x6_c79d_2dab, 0x7_3cbb_3935,
    0x8_9c15_5bd3, 0x8_d6a4_6198, 0x9_1133_675d, 0xa_708d_89fb, 0xa_e5ab_9585, 0xb_9558_a6d4,
    0xb_9874_3ab2, 0xd_6cec_68da, 0x1_506b_caef, 0x4_becd_217a, 0x4_f95c_273f, 0x6_58b6_49dd,
    0xa_76c4_b1b7, 0xe_cf62_1f56, 0x1_c8a5_6a57, 0x3_628e_92ba, 0x5_3706_c0e2, 0x5_e6b3_d231,
    0x7_809c_fa94, 0xe_97ee_ad6f, 0x5_af40_604a, 0x7_4929_88ad, 0xe_d599_4712, 0x5_ecea_f9ed,
    0x7_c163_2815, 0xc_1a00_95b4, 0xe_9e25_d52b, 0x3_a670_5419, 0xa_8333_012f, 0x4_ce57_04d0,
    0x5_08e6_0a95, 0x8_7747_6120, 0xa_864e_950d, 0xe_a45c_fce7, 0x1_9da0_47e8, 0x2_4d4d_5937,
    0x6_e079_cc9b, 0x9_9f2e_11d7, 0x3_3aa5_0429, 0x4_99ff_26c7, 0x5_0f1d_3251, 0x6_6e77_54ef,
    0x9_6ad6_33ce, 0x9_a565_3993, 0xa_ca30_566c, 0xc_298a_790a, 0x8_be44_b65d, 0xd_c68f_354b,
    0x1_6f7f_919b, 0x4_dde0_e826, 0xd_548c_bd9f, 0xe_0439_ceee, 0xf_d8b1_fd16, 0x7_6521_bb7b,
    0xd_9237_5742, 0xc_ab16_d40c, 0x7_30c9_dd72, 0xa_d9ba_39c2, 0xb_1449_3f87, 0x5_2b15_651f,
    0x1_8540_9cad, 0x7_7ae2_c68d, 0x9_4f5a_f4b5, 0x0_a13b_ad55, 0x6_1ea4_37cd, 0xa_0223_99e2,
    0x2_03b1_63d1, 0x7_bba8_f40e, 0x9_5bc9_442d, 0x4_1c0b_5358, 0x8_e9c6_cc81, 0x0_eb54_9670,
    0x9_da3a_0b51, 0xd_832a_67a1, 0xd_cd43_50bc, 0x4_aa05_fdd2, 0x6_0c7b_b44e, 0x4_b358_b96c,
    0x0_6729_9b45, 0xb_9c89_b5fa, 0x6_975a_caea, 0x6_2b8f_7afa, 0x3_3567_c3d7, 0xb_ac13_9950,
    0xa_5927_c62a, 0x5_c916_e6a4, 0x2_60ec_b7d5, 0x2_9b7b_bd9a, 0x9_0320_5f26, 0xa_e722_70a4,
    0x3_d2ec_51a7, 0x8_2ea5_5324, 0x1_1a6f_3427, 0x1_ca1c_4576, 0xa_40c8_1aef, 0xb_ddcc_d730,
    0x0_e617_561e, 0x9_6931_7b0f, 0x6_7f78_1364, 0x6_1091_2f96, 0xb_2549_fdfc, 0x0_6e5a_aa6b,
    0xb_6c47_5339, 0xc_5683_6a4d, 0x8_44e3_51eb, 0x4_647f_83b4, 0x0_908a_04f5, 0x7_f510_34c9,
    0xa_ee53_7fca, 0x5_e924_94ba, 0xd_4458_08f4, 0x2_8d68_b563, 0x0_4d25_374b, 0x2_bc06_5f65,
    0x9_6dc3_ea0c, 0x4_b2ad_e817, 0x0_7c3f_d502, 0xe_768b_5caf, 0x1_7605_cf6c, 0x1_8274_1ee4,
    0x6_2846_097c, 0x7_2b5e_bf80, 0x2_63da_6e13, 0xf_a841_bcb5, 0x7_e45e_8c69, 0x6_53c8_1fa0,
    0x7_443b_5e70, 0x0_a523_4afd, 0x7_4756_f24e, 0x1_57eb_f02a, 0x8_2ef4_6939, 0x8_0d42_0264,
    0x2_aeed_3e98, 0xb_0a1d_d4f8, 0xb_5436_be13, 0x7_b7b4_b13b, 0x1_ce80_d6d3, 0x1_6c08_427d,
    0xe_e544_62dd, 0x1_f764_4cce, 0x9_c7b5_cc92, 0xe_3691_38f8, 0x5_d5a6_6e91, 0x4_85d6_2f49,
    0xe_6e81_9e94, 0xb_1f34_0eb5, 0x0_9d19_8ce2, 0xd_6071_7437, 0x0_196b_856c, 0xf_0a61_73a5,
    0x1_2c0e_1ec6, 0x6_2b82_d5cf, 0xa_d154_c067, 0xc_e377_8832, 0x6_b0a7_b864, 0x4_c768_6694,
    0x5_058f_f3ec, 0xd_5e21_ea23, 0x9_ff4a_76ee, 0x9_dd98_1019, 0x1_bad4_d30a, 0xc_6018_96d1,
    0x9_7343_9b48, 0x1_ce74_31a8, 0x5_7a80_21d6, 0xf_9dba_96e6, 0x8_3a2e_4e7c, 0x8_ea58_5380,
    0xa_f6c0_e744, 0x8_75b7_3bab, 0xd_a34c_a901, 0x2_ab97_27ef, 0xd_39f2_1b9a, 0x8_a10b_742f,
    0x5_f895_2dba, 0xf_8da7_1ab0, 0xc_25f9_df96, 0x0_6f8a_5d94, 0xe_42e6_3e1a, 0xb_7840_9d1b,
    0x7_9222_9add, 0x5_acf8_c455, 0x2_fc29_a9b0, 0xe_a486_237b, 0xb_0c96_85a0, 0x1_ad74_8a47,
    0x0_3b47_12d5, 0xf_2921_6d30, 0x8_dad6_5e49, 0x0_a2cf_09dd, 0x0_b5f1_74c6, 0xe_54f5_7743,
    0xb_9cf5_4d78, 0x4_a312_a88a, 0x2_7bab_c962, 0xb_8689_7111, 0xf_2ff6_c116, 0x8_2274_bd8a,
    0x9_7023_505e, 0x5_2d46_edd1, 0x5_85c1_f538, 0xb_ddd0_0e43, 0x5_590b_74df, 0x7_2940_4a1f,
    0x6_5320_855e, 0xd_3d4b_6956, 0x7_ae37_4f14, 0x2_d7a6_0e06, 0x3_15cd_9b5e, 0xf_d36b_4eac,
    0xf_1df7_642b, 0x5_5db2_7726, 0x8_f15e_bc19, 0x9_92f8_c531, 0x6_2dea_2a40, 0x9_2827_5cab,
    0x6_9c26_3cb9, 0xa_774c_ca9e, 0x2_66b2_110e, 0x1_b14a_cbb8, 0x6_24b8_a71b, 0x1_c539_406b,
    0x3_086d_529b, 0x0_111d_d66e, 0x9_8cd6_30bf, 0x8_b9d1_ffdc, 0x7_2b2f_61e7, 0x9_ed9d_672b,
    0x9_6cdd_15f3, 0x6_366c_2504, 0x6_ca9d_f73a, 0xa_066d_60f0, 0xe_7a4b_8add, 0x8_2646_47ef,
    0xa_a195_bf81, 0x9_a3db_8244, 0x0_14d2_df6a, 0x0_b632_65b7, 0x2_f010_de73, 0x9_7e77_4986,
    0x2_48af_fc29, 0xf_b57d_cd11, 0x0_b1a7_e4d9, 0x4_bfa2_d07d, 0x5_4e5c_df96, 0x4_c15c_1c86,
    0xc_d9c6_1166, 0x4_9938_0b2a, 0x5_4030_8d09, 0x8_b63f_e66f, 0xc_81ae_b35e, 0x8_6fe0_bd5c,
    0xc_e248_0c2a, 0x1_ab29_ee60, 0x8_048d_aa15, 0xd_bfeb_2d39, 0x5_67c9_858c, 0x2_b6ed_c5bc,
    0x2_078f_ca82, 0xa_dacc_22aa, 0xb_9248_6f49, 0x5_1fac_5964, 0x6_91ee_6420, 0xf_63b3_e129,
    0x3_9be7_e572, 0xd_a2ce_6c74, 0x2_0cf1_7a5c, 0xe_e55f_9b6e, 0xf_b857_2726, 0xb_2c2d_e548,
    0xc_aa9b_ce92, 0xa_e918_2db3, 0x7_4b6e_5bd1, 0x1_37b2_52af, 0x5_1f68_6881, 0xd_672f_6c02,
    0x6_5414_6ce4, 0xf_944b_c825, 0xe_8327_f809, 0x7_6a73_fd59, 0xf_79da_4cb4, 0x9_56f8_099b,
    0x7_b5f2_655c, 0xd_06b1_14a6, 0xd_0697_ca50, 0x2_7c39_0797, 0xb_c61e_d9b2, 0xc_c12d_d19b,
    0xe_b781_8d2c, 0x0_92fc_ecda, 0x8_9ded_4ea1, 0x2_56a0_ba34, 0xb_6948_e627, 0x1_ef6b_1054,
    0x8_6392_94a2, 0xe_da37_80a4, 0x3_9ee2_af1d, 0xc_d257_edc5, 0x2_d9d6_bc22, 0x1_21d3_b47d,
    0x3_7e23_f8ad, 0x1_19f3_1cf6, 0x2_c97f_4f09, 0xd_502a_bfe0, 0x1_0bc3_ca77, 0x5_3d71_90ef,
    0x9_0c3e_62a6, 0x7_e9eb_f675, 0x9_79ce_23d1, 0x2_7f0c_98e9, 0xe_afb4_ae59, 0x7_ca7f_e2bd,
    0x1_490c_a8f6, 0x9_1233_87ba, 0xb_3bc7_3888, 0x3_ea87_e325, 0x4_8889_64aa, 0xa_0188_a6b9,
    0xc_d383_c666, 0x4_0029_a3fd, 0xe_1c00_ac5c, 0x3_9e6f_2b6e, 0xd_e664_f622, 0xe_979a_75e8,
    0x7_c6b4_c86c, 0xf_d492_e071, 0x8_fbb3_5118, 0x4_0b4a_09b7, 0xa_f80b_d6da, 0x7_0e0b_2521,
    0x2_f5c5_4d93, 0x3_f4a1_18d5, 0x0_9c18_97b9, 0x0_7977_6eac, 0x0_84b0_0b17, 0x3_a95a_d90e,
    0x2_8c54_4095, 0x3_9d45_7c05, 0x7_a379_1a78, 0xb_b770_e22e, 0x9_a822_bd6c, 0x6_8a4b_1fed,
    0xa_5fd2_7b3b, 0x0_c399_5b79, 0xd_1519_dff1, 0x8_e7ee_e359, 0xc_d3ca_50b1, 0xb_73b8_b793,
    0x5_7aca_1c43, 0xe_c265_5277, 0x7_85a2_c1b3, 0x7_5a07_985a, 0xa_4b01_eb69, 0xa_18a1_1347,
    0xd_b1f2_8ca3, 0x8_77ec_3e25, 0x3_1f63_41b8, 0x1_363a_3a4c, 0x0_75d8_b9ba, 0x7_ae07_92a9,
    0xa_83a2_1651, 0x7_f08f_9fb5, 0x0_d0cf_73a9, 0xb_04dc_c98e, 0xf_65c7_b0f8, 0x6_5dda_f69a,
    0x2_cf9b_86b3, 0x1_4cb5_1e25, 0xf_4802_7b5b, 0x0_ec26_ea8b, 0x4_4baf_d45c, 0xb_12c7_c0c4,
    0x9_59fd_9d82, 0xc_77c9_725a, 0x4_8a22_d462, 0x8_398e_8072, 0xe_c89b_05ce, 0xb_b682_d4c9,
    0xe_5a86_d2ff, 0x3_58f0_1134, 0x8_556d_dcf6, 0x6_7584_b6e2, 0x1_1609_439f, 0x0_8488_816e,
    0xa_af1a_2c46, 0xf_8798_98cf, 0x8_bbe5_e2f7, 0x1_01ee_e363, 0x6_90f6_9377, 0xf_5bd9_3cd9,
    0xc_ea4c_2bf6, 0x9_550b_e706, 0x2_c5b3_8a60, 0xe_7203_3547, 0x4_458b_0629, 0xe_e8d9_ed41,
    0xd_2f91_8d72, 0x7_8dc3_9fd3, 0x8_2126_36f6, 0x7_450a_72a7, 0xc_4f0c_f4c6, 0x3_67bc_ddcd,
    0xc_1caf_8cc6, 0xa_7f5b_853d, 0x9_d536_818b, 0x5_35e0_21b0, 0xa_7eb8_729e, 0x4_22a6_7b49,
    0x9_29e9_28a6, 0x4_8e8a_efcc, 0xa_9897_393c, 0x5_eb81_d37e, 0x1_e802_87b7, 0x3_4770_d903,
    0x2_eef8_6728, 0x5_9266_ccb6, 0x0_110b_ba61, 0x1_dfd2_84ef, 0x4_4743_9d1b, 0xf_ece0_e599,
    0x9_309f_3703, 0x8_0764_d1dd, 0x3_53f1_e6a0, 0x2_c1c1_2dcc, 0xc_1d21_b9d7, 0x4_57ee_453e,
    0xd_66fa_f540, 0x4_4831_e652, 0xc_fd49_a848, 0x9_312d_4133, 0x3_f097_d3ee, 0x8_c9eb_ef7a,
    0xa_99e2_9e88, 0x0_e9fa_b22c, 0x4_e748_f4fb, 0xe_cdee_4288, 0xa_bce5_f1d0, 0xc_42f6_876c,
    0x7_ed40_2ea0, 0xe_5c42_42c3, 0xd_5b2c_31ae, 0x2_8686_3be6, 0x1_6044_4d94, 0x5_f0f5_808e,
    0xa_e3d4_4b2a, 0x9_f5c5_d109, 0x8_ad93_16d7, 0x3_422b_a064, 0x2_fed1_1d56, 0xb_ea6e_3e04,
    0x0_4b02_9eec, 0x6_deed_7435, 0x3_718c_e17c, 0x5_5857_f5e2, 0x2_edac_7b62, 0x0_85d6_c512,
    0xd_6ca8_8e0f, 0x2_b7e1_fc69, 0xa_699d_5c1b, 0xf_05ad_74de, 0x4_cf5f_b56d, 0x5_725e_07e1,
    0x7_2f18_a2de, 0x1_cec5_2609, 0x4_8534_243c, 0x2_523a_4d69, 0x3_5c1b_80d1, 0xa_4d73_38a7,
    0x0_db1a_f012, 0xe_61a9_475d, 0x0_5df0_3f91, 0x9_7ae2_60bb, 0x3_2d62_7fef, 0xb_640f_73c2,
    0x4_5a1a_c9c6, 0x6_a220_2de1, 0x5_7d3e_25f2, 0x5_aa9f_986e, 0x0_cc85_9d8a, 0xe_3ec6_cca8,
    0x5_4e95_e1ae, 0x4_4688_7b06, 0x7_5167_32be, 0x3_817a_c8f5, 0x3_e26d_938c, 0xa_a81b_c235,
    0xd_f387_ca1b, 0x0_f3a3_b3f2, 0xb_4bf6_9677, 0xa_e218_68ed, 0x8_1e1d_2d9d, 0xa_0a9e_a14c,
    0x8_eee2_97a9, 0x4_740c_0559, 0xe_8b14_1837, 0xa_c69e_0a3d, 0x9_ed83_a1e1, 0x5_edb5_5ecb,
    0x0_7340_fe81, 0x5_0dfb_c6bf, 0x4_f583_508a, 0xc_b1fb_78bc, 0x4_025c_ed2f, 0x3_9791_ebec,
    0x5_3ee3_88f1, 0x7_d6c0_bd23, 0x9_3a99_5fbe, 0x8_a417_28de, 0x2_fe70_e053, 0xa_b3db_443a,
    0x1_364e_db05, 0x4_7b6e_eed6, 0x1_2e71_af01, 0x5_2ff8_3587, 0x3_a157_5dd8, 0x3_feaa_3564,
    0xe_acf7_8ba7, 0x0_872b_94f8, 0xd_a8dd_f9a2, 0x9_aa92_0d2b, 0x1_f350_ed36, 0x1_8a5e_861f,
    0x2_c35b_89c3, 0x3_347a_c48a, 0x7_f23e_022e, 0x2_4590_68fb, 0xe_83be_4b73,
];
