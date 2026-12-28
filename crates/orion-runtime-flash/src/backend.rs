use crate::MAX_ECHO;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Device,
    Version,
    InvalidInput,
    InvalidOutput,
    OutputLimit,
    Boot,
    Call,
    Snapshot,
    Restore,
    Clone,
}
/// Version, one-byte length and uninterpreted bytes. There are no paths,
/// function selectors, capabilities or commands in the probe envelope.
pub fn request(payload: &[u8]) -> Result<Vec<u8>, Failure> {
    if payload.is_empty() || payload.len() > MAX_ECHO {
        return Err(Failure::InvalidInput);
    }
    let mut v = Vec::with_capacity(2 + payload.len());
    v.extend([1, payload.len() as u8]);
    v.extend_from_slice(payload);
    Ok(v)
}
pub fn verify_response(input: &[u8], step: u32, output: &[u8]) -> Result<(), Failure> {
    if output.len() > MAX_ECHO + 6 {
        return Err(Failure::OutputLimit);
    }
    let valid = input.len() >= 3
        && input.len() <= MAX_ECHO + 2
        && input[0] == 1
        && input.len() == usize::from(input[1]) + 2;
    if !valid
        || step == 0
        || output.len() != 4 + input.len()
        || output[..4] != step.to_le_bytes()
        || output[4..] != *input
    {
        return Err(Failure::InvalidOutput);
    }
    Ok(())
}

#[test]
fn strictly_bounded_input_and_correlated_response() {
    assert_eq!(request(&[]), Err(Failure::InvalidInput));
    assert_eq!(request(&[0; MAX_ECHO + 1]), Err(Failure::InvalidInput));
    let input = request(&[17; MAX_ECHO]).unwrap();
    let mut output = 1u32.to_le_bytes().to_vec();
    output.extend(&input);
    verify_response(&input, 1, &output).unwrap();
    assert_eq!(
        verify_response(&input, 2, &output),
        Err(Failure::InvalidOutput)
    );
    for i in 0..output.len() {
        assert!(verify_response(&input, 1, &output[..i]).is_err());
    }
    output[5] = 0;
    assert!(verify_response(&input, 1, &output).is_err());
    output.push(0);
    assert_eq!(
        verify_response(&input, 1, &output),
        Err(Failure::OutputLimit)
    );
}
