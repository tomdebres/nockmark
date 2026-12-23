//! STARK-validity verification (M2 Task 5): wraps the nockchain `roswell`
//! crate's kernel to check that a proof jam is a valid STARK proof.

use nockapp::kernel::boot::Cli as BootCli;
use nockapp::NockAppError;
use roswell::Roswell;
use zkvm_jetpack::hot::produce_prover_hot_state;

pub struct Verifier {
    roswell: Roswell,
}

impl Verifier {
    pub async fn boot() -> Result<Self, NockAppError> {
        let cli = <BootCli as clap::Parser>::parse_from(["nockmark-verifier"]);
        let roswell = Roswell::boot_with_hot_state(cli, &produce_prover_hot_state()).await?;
        Ok(Self { roswell })
    }

    pub async fn verify(&mut self, proof_jam: &[u8]) -> Result<bool, NockAppError> {
        let Ok(proof) = crate::zkv5::decode_proof(proof_jam) else {
            return Ok(false);
        };
        // A mangled-but-decodable proof can make the kernel poke itself
        // error out rather than return `false`; treat that the same as an
        // explicit invalid-proof result.
        match self.roswell.check_proof(&proof).await {
            Ok(b) => Ok(b),
            Err(_) => Ok(false),
        }
    }
}
